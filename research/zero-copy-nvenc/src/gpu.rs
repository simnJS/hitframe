//! wgpu side: Vulkan device, the sprite renderer (4x MSAA resolved into an
//! RGBA8 texture, like crates/render) and the YUV packing passes.

use anyhow::{Context, Result, bail, ensure};
use wgpu::util::DeviceExt;

use crate::scene::{self, Frame, Sprite};

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const MSAA: u32 = 4;

pub struct Gpu {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl Gpu {
    /// Vulkan only: the zero-copy path needs Vulkan external memory.
    pub fn new() -> Result<Gpu> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let mut adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
        // NVIDIA first, then any discrete GPU.
        adapters.sort_by_key(|a| {
            let i = a.get_info();
            (
                i.vendor != 0x10de,
                i.device_type != wgpu::DeviceType::DiscreteGpu,
            )
        });
        let adapter = adapters.into_iter().next().context("no Vulkan adapter")?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("zero-copy"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                memory_hints: wgpu::MemoryHints::Performance,
                ..Default::default()
            }))?;
        Ok(Gpu {
            adapter,
            device,
            queue,
        })
    }

    pub fn name(&self) -> String {
        let i = self.adapter.get_info();
        format!("{} ({:?}, {})", i.name, i.backend, i.driver_info)
    }
}

/// Which packing pass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pack {
    /// NVENC NV12 with a row pitch.
    Nv12 { pitch: u32 },
    /// ffmpeg yuv420p, tightly packed.
    I420,
}

impl Pack {
    pub fn bytes(self, width: u32, height: u32) -> u64 {
        let (w, h) = (width as u64, height as u64);
        match self {
            Pack::Nv12 { pitch } => pitch as u64 * h * 3 / 2,
            Pack::I420 => w * h * 3 / 2,
        }
    }
}

pub struct Renderer {
    pub width: u32,
    pub height: u32,
    device: wgpu::Device,
    queue: wgpu::Queue,
    msaa_view: wgpu::TextureView,
    resolved_view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    atlas: wgpu::BindGroup,
    background: wgpu::BindGroup,
    globals: wgpu::BindGroup,
    instances: wgpu::Buffer,
    convert_layout: wgpu::BindGroupLayout,
    nv12: wgpu::ComputePipeline,
    i420: wgpu::ComputePipeline,
    frame: Frame,
    upload: Vec<Sprite>,
}

impl Renderer {
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> Result<Renderer> {
        ensure!(
            width.is_multiple_of(8) && height.is_multiple_of(2),
            "width must be a multiple of 8, height even"
        );
        let device = gpu.device.clone();
        let queue = gpu.queue.clone();
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target = |label, samples, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: COLOR_FORMAT,
                    usage,
                    view_formats: &[],
                    texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
                })
                .create_view(&Default::default())
        };
        let msaa_view = target("frame-msaa", MSAA, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let resolved_view = target(
            "frame",
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );

        // Textures.
        let levels = scene::atlas();
        let atlas_tex = device.create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: Some("atlas"),
                size: wgpu::Extent3d {
                    width: scene::ATLAS_SIZE,
                    height: scene::ATLAS_SIZE,
                    depth_or_array_layers: scene::LAYERS,
                },
                mip_level_count: levels.len() as u32,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
            },
            wgpu::util::TextureDataOrder::MipMajor,
            &levels.concat(),
        );
        let (bw, bh, bg_px) = scene::background();
        let bg_tex = device.create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: Some("background"),
                size: wgpu::Extent3d {
                    width: bw,
                    height: bh,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &bg_px,
        );
        let array_view = |t: &wgpu::Texture| {
            t.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("textures"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let tex_group = |view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &tex_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            })
        };
        let atlas = tex_group(&array_view(&atlas_tex));
        let background = tex_group(&array_view(&bg_tex));

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: bytemuck::cast_slice(&[width as f32, height as f32, 0.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let globals = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/sprite.wgsl"));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprites"),
            bind_group_layouts: &[Some(&tex_layout), Some(&globals_layout)],
            immediate_size: 0,
        });
        let attrs = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4,
            4 => Float32, 5 => Uint32, 6 => Uint32
        ];
        let premul = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sprites"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Sprite>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: MSAA,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(premul),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sprites"),
            size: (8192 * std::mem::size_of::<Sprite>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let convert_shader =
            device.create_shader_module(wgpu::include_wgsl!("shaders/convert.wgsl"));
        let convert_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
        let convert_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("convert"),
            bind_group_layouts: &[Some(&convert_layout)],
            immediate_size: 0,
        });
        let compute = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&convert_pl),
                module: &convert_shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let nv12 = compute("nv12_main");
        let i420 = compute("i420_main");

        Ok(Renderer {
            width,
            height,
            device,
            queue,
            msaa_view,
            resolved_view,
            pipeline,
            atlas,
            background,
            globals,
            instances,
            convert_layout,
            nv12,
            i420,
            frame: Frame {
                background: bytemuck::Zeroable::zeroed(),
                sprites: Vec::new(),
            },
            upload: Vec::new(),
        })
    }

    /// Bind group packing the frame into `target` (whole buffer) with `pack`.
    pub fn pack_group(&self, target: &wgpu::Buffer, pack: Pack) -> Result<wgpu::BindGroup> {
        let (pitch, chroma) = match pack {
            Pack::Nv12 { pitch } => {
                ensure!(
                    pitch.is_multiple_of(4) && pitch >= self.width,
                    "bad NV12 pitch {pitch}"
                );
                (pitch, pitch * self.height)
            }
            Pack::I420 => (self.width, 0),
        };
        if target.size() < pack.bytes(self.width, self.height) {
            bail!("pack target too small");
        }
        let params = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("convert-params"),
                contents: bytemuck::cast_slice(&[self.width, self.height, pitch, chroma]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        Ok(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("convert"),
            layout: &self.convert_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.resolved_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: target.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        }))
    }

    /// Record the frame at `t` seconds, then its packing into the target of
    /// `pack_group` (made by [`Renderer::pack_group`] with the same `pack`).
    pub fn encode(
        &mut self,
        t: f64,
        pack: Pack,
        pack_group: &wgpu::BindGroup,
    ) -> wgpu::CommandEncoder {
        scene::build(t, self.width, self.height, &mut self.frame);
        self.upload.clear();
        self.upload.push(self.frame.background);
        self.upload.extend_from_slice(&self.frame.sprites);
        let bytes: &[u8] = bytemuck::cast_slice(&self.upload);
        if bytes.len() as u64 > self.instances.size() {
            self.instances = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sprites"),
                size: (bytes.len() as u64).next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        self.queue.write_buffer(&self.instances, 0, bytes);

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.msaa_view,
                    depth_slice: None,
                    resolve_target: Some(&self.resolved_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass.set_bind_group(1, &self.globals, &[]);
            pass.set_bind_group(0, &self.background, &[]);
            pass.draw(0..6, 0..1);
            pass.set_bind_group(0, &self.atlas, &[]);
            pass.draw(0..6, 1..self.upload.len() as u32);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("pack"),
                timestamp_writes: None,
            });
            let (pipeline, block_w) = match pack {
                Pack::Nv12 { .. } => (&self.nv12, 4),
                Pack::I420 => (&self.i420, 8),
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, pack_group, &[]);
            let blocks_x = self.width / block_w;
            let blocks_y = self.height / 2;
            pass.dispatch_workgroups(blocks_x.div_ceil(16), blocks_y.div_ceil(8), 1);
        }
        encoder
    }
}
