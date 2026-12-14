//! Copy of the finished frame into a caller's texture view of any colour
//! format: a browser canvas (`Bgra8Unorm` / `Rgba8Unorm`), a window surface,
//! a test texture. One full-screen triangle; see `shaders/present.wgsl` for
//! how sRGB targets keep the video's colours.

use crate::gpu::Gpu;

pub(crate) struct Present {
    bgl: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    /// One pipeline per target format met so far.
    pipelines: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    params: wgpu::Buffer,
    /// Frame texels per target pixel, as last written to `params`.
    scale: [f32; 2],
    /// Bind group over the frame, for [`Gpu::targets_generation`].
    bind_group: Option<(u64, wgpu::BindGroup)>,
}

impl Present {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Present {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("present"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("present"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/present.wgsl"));
        let scale = [1.0f32, 1.0];
        let params = crate::gpu::create_buffer_init(
            device,
            queue,
            "present",
            &params_bytes(scale),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        Present {
            bgl,
            layout,
            shader,
            pipelines: Vec::new(),
            params,
            scale,
            bind_group: None,
        }
    }

    /// Build the pipeline for `format` now (it is otherwise built on its
    /// first use).
    pub fn prepare(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        if self.pipelines.iter().any(|(f, _)| *f == format) {
            return;
        }
        let entry = if format.has_srgb_suffix() {
            "fs_srgb"
        } else {
            "fs_main"
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("present"),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        self.pipelines.push((format, pipeline));
    }

    /// Record the copy of `gpu`'s finished frame into `view` (of `format`,
    /// `size` px).
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) {
        let device = &gpu.ctx.device;
        self.prepare(device, format);
        let scale = [
            gpu.width() as f32 / size.0.max(1) as f32,
            gpu.height() as f32 / size.1.max(1) as f32,
        ];
        if scale != self.scale {
            gpu.ctx
                .queue
                .write_buffer(&self.params, 0, &params_bytes(scale));
            self.scale = scale;
        }
        let generation = gpu.targets_generation();
        if self.bind_group.as_ref().map(|b| b.0) != Some(generation) {
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("present"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(gpu.output_view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.params.as_entire_binding(),
                    },
                ],
            });
            self.bind_group = Some((generation, bind_group));
        }
        let pipeline = &self
            .pipelines
            .iter()
            .find(|(f, _)| *f == format)
            .expect("pipeline prepared above")
            .1;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bind_group.as_ref().expect("set above").1, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn params_bytes(scale: [f32; 2]) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&scale[0].to_le_bytes());
    b[4..8].copy_from_slice(&scale[1].to_le_bytes());
    b
}
