//! Native video path: a compute pass packs the finished frame into RGBA or
//! YUV 4:2:0 (BT.709 limited), copied into a ring of staging buffers mapped
//! asynchronously while later frames render. Not built for wasm32 (compute
//! shaders and storage buffers are not in WebGL2, and the browser draws
//! straight into its canvas).

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use anyhow::{Context, bail};
use image::RgbaImage;

use crate::FrameFormat;
use crate::frame::FrameBuilder;
use crate::gpu::{Gpu, create_buffer_init};

/// Frames in flight between submission and hand-off to the sink.
const RING: usize = 6;

const MAP_PENDING: u8 = 0;
const MAP_OK: u8 = 1;
const MAP_FAILED: u8 = 2;

struct Slot {
    buffer: wgpu::Buffer,
    pending: Option<(Option<wgpu::SubmissionIndex>, Arc<AtomicU8>)>,
}

pub(crate) struct Readback {
    width: u32,
    height: u32,
    yuv_pipeline: wgpu::ComputePipeline,
    rgba_pipeline: wgpu::ComputePipeline,
    convert_bind_group: wgpu::BindGroup,
    convert_bind_group_rgba: wgpu::BindGroup,
    out_buffer: wgpu::Buffer,
    format: FrameFormat,
    ring: Vec<Slot>,
    ring_next: usize,
    image_staging: Option<wgpu::Buffer>,
}

impl Readback {
    /// Packing and readback of `gpu`'s frames in `format` (odd sizes fall
    /// back to RGBA). `gpu`'s targets must not change afterwards.
    pub fn new(gpu: &Gpu, format: FrameFormat) -> Readback {
        let device = &gpu.ctx.device;
        let queue = &gpu.ctx.queue;
        let (width, height) = (gpu.width(), gpu.height());
        let convert_shader =
            device.create_shader_module(wgpu::include_wgsl!("shaders/convert.wgsl"));

        // Packing pass (reads the accumulation target under motion blur).
        let format = match format {
            FrameFormat::Yuv420p if width.is_multiple_of(2) && height.is_multiple_of(2) => {
                FrameFormat::Yuv420p
            }
            _ => FrameFormat::Rgba,
        };
        let rgba_bytes = FrameFormat::Rgba.frame_bytes(width, height) as u64;
        let convert_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("convert"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let out_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("packed-frame"),
            size: rgba_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let params = |fmt: FrameFormat| {
            let words = padded_bytes(fmt, width, height) / 4;
            let mut b = [0u8; 16];
            b[0..4].copy_from_slice(&width.to_le_bytes());
            b[4..8].copy_from_slice(&height.to_le_bytes());
            b[8..12].copy_from_slice(&(words as u32).to_le_bytes());
            create_buffer_init(
                device,
                queue,
                "convert-params",
                &b,
                wgpu::BufferUsages::UNIFORM,
            )
        };
        let rgba_params = params(FrameFormat::Rgba);
        let yuv_params = params(FrameFormat::Yuv420p);
        let make_convert_bg = |params: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("convert"),
                layout: &convert_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(gpu.output_view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: out_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: params.as_entire_binding(),
                    },
                ],
            })
        };
        let convert_bind_group = make_convert_bg(match format {
            FrameFormat::Rgba => &rgba_params,
            FrameFormat::Yuv420p => &yuv_params,
        });
        let convert_bind_group_rgba = make_convert_bg(&rgba_params);
        let convert_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("convert"),
            bind_group_layouts: &[Some(&convert_bgl)],
            immediate_size: 0,
        });
        let compute = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&convert_layout),
                module: &convert_shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let yuv_pipeline = compute("yuv_main");
        let rgba_pipeline = compute("rgba_main");

        let staging_size = padded_bytes(format, width, height);
        let ring = (0..RING)
            .map(|i| Slot {
                buffer: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("readback-{i}")),
                    size: staging_size,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                pending: None,
            })
            .collect();

        Readback {
            width,
            height,
            yuv_pipeline,
            rgba_pipeline,
            convert_bind_group,
            convert_bind_group_rgba,
            out_buffer,
            format,
            ring,
            ring_next: 0,
            image_staging: None,
        }
    }

    pub fn format(&self) -> FrameFormat {
        self.format
    }

    fn encode_convert(&self, encoder: &mut wgpu::CommandEncoder, format: FrameFormat) {
        let (pipeline, bind_group) = match (format, self.format) {
            (FrameFormat::Yuv420p, _) => (&self.yuv_pipeline, &self.convert_bind_group),
            (FrameFormat::Rgba, FrameFormat::Rgba) => {
                (&self.rgba_pipeline, &self.convert_bind_group)
            }
            (FrameFormat::Rgba, FrameFormat::Yuv420p) => {
                (&self.rgba_pipeline, &self.convert_bind_group_rgba)
            }
        };
        let words = padded_bytes(format, self.width, self.height) / 4;
        let groups = words.div_ceil(256) as u32;
        let gx = groups.min(32768);
        let gy = groups.div_ceil(gx);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("pack"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.dispatch_workgroups(gx, gy, 1);
    }

    /// Render a frame into the ring. If the ring slot is still holding an
    /// older frame, that frame is handed to `sink` first. Frames reach the
    /// sink in submission order.
    pub fn submit(
        &mut self,
        gpu: &mut Gpu,
        frame: &[FrameBuilder],
        sink: &mut dyn FnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let slot = self.ring_next;
        self.ring_next = (self.ring_next + 1) % RING;
        self.drain_slot(&gpu.ctx.device, slot, sink)?;

        let mut encoder = gpu.encode_render(frame);
        self.encode_convert(&mut encoder, self.format);
        let bytes = padded_bytes(self.format, self.width, self.height);
        encoder.copy_buffer_to_buffer(&self.out_buffer, 0, &self.ring[slot].buffer, 0, bytes);
        let index = gpu.ctx.queue.submit(Some(encoder.finish()));
        let state = Arc::new(AtomicU8::new(MAP_PENDING));
        let s = state.clone();
        self.ring[slot]
            .buffer
            .map_async(wgpu::MapMode::Read, .., move |r| {
                s.store(
                    if r.is_ok() { MAP_OK } else { MAP_FAILED },
                    Ordering::Release,
                );
            });
        self.ring[slot].pending = Some((index, state));
        let _ = gpu.ctx.device.poll(wgpu::PollType::Poll);
        Ok(())
    }

    /// Hand every frame still in flight to `sink`, oldest first.
    pub fn flush(
        &mut self,
        device: &wgpu::Device,
        sink: &mut dyn FnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        for k in 0..RING {
            let slot = (self.ring_next + k) % RING;
            self.drain_slot(device, slot, sink)?;
        }
        Ok(())
    }

    /// Forget frames in flight (after an error).
    pub fn abandon(&mut self, device: &wgpu::Device) {
        for slot in &mut self.ring {
            if let Some((index, state)) = slot.pending.take() {
                let _ = device.poll(wgpu::PollType::Wait {
                    submission_index: index,
                    timeout: None,
                });
                if state.load(Ordering::Acquire) == MAP_OK {
                    slot.buffer.unmap();
                }
            }
        }
        self.ring_next = 0;
    }

    fn drain_slot(
        &mut self,
        device: &wgpu::Device,
        slot: usize,
        sink: &mut dyn FnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let Some((index, state)) = self.ring[slot].pending.take() else {
            return Ok(());
        };
        wait_mapped(device, index, &state)?;
        let len = self.format.frame_bytes(self.width, self.height) as u64;
        let result = {
            let view = self.ring[slot].buffer.get_mapped_range(..)?;
            sink(&view[..len as usize])
        };
        self.ring[slot].buffer.unmap();
        result
    }

    /// Render a frame and read it back as an RGBA image (synchronous).
    pub fn render_image(
        &mut self,
        gpu: &mut Gpu,
        frame: &[FrameBuilder],
    ) -> anyhow::Result<RgbaImage> {
        let bytes = padded_bytes(FrameFormat::Rgba, self.width, self.height);
        if self.image_staging.is_none() {
            self.image_staging = Some(gpu.ctx.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("image-readback"),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let mut encoder = gpu.encode_render(frame);
        self.encode_convert(&mut encoder, FrameFormat::Rgba);
        let staging = self.image_staging.as_ref().unwrap();
        encoder.copy_buffer_to_buffer(&self.out_buffer, 0, staging, 0, bytes);
        let index = gpu.ctx.queue.submit(Some(encoder.finish()));
        let state = Arc::new(AtomicU8::new(MAP_PENDING));
        let s = state.clone();
        staging.map_async(wgpu::MapMode::Read, .., move |r| {
            s.store(
                if r.is_ok() { MAP_OK } else { MAP_FAILED },
                Ordering::Release,
            );
        });
        wait_mapped(&gpu.ctx.device, index, &state)?;
        let data = {
            let view = staging.get_mapped_range(..)?;
            view[..(self.width * self.height * 4) as usize].to_vec()
        };
        staging.unmap();
        RgbaImage::from_raw(self.width, self.height, data).context("frame buffer size")
    }
}

fn wait_mapped(
    device: &wgpu::Device,
    index: Option<wgpu::SubmissionIndex>,
    state: &AtomicU8,
) -> anyhow::Result<()> {
    loop {
        match state.load(Ordering::Acquire) {
            MAP_OK => return Ok(()),
            MAP_FAILED => bail!("mapping the readback buffer failed"),
            _ => {}
        }
        device
            .poll(wgpu::PollType::Wait {
                submission_index: index.clone(),
                timeout: None,
            })
            .context("waiting for the GPU")?;
    }
}

/// Output size rounded up to whole u32 words.
fn padded_bytes(format: FrameFormat, width: u32, height: u32) -> u64 {
    (format.frame_bytes(width, height) as u64).div_ceil(4) * 4
}
