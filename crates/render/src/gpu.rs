//! wgpu side shared by every target: the device, the offscreen MSAA frame
//! target, the pipelines and the per-frame encoding of the draw lists. A
//! finished frame is then either copied into any texture view
//! ([`crate::present`]: a browser canvas, a window, a test texture) or packed
//! and read back for the video encoder ([`crate::readback`], native only).
//!
//! The draw path fits WebGL2 (`wgpu::Limits::downlevel_webgl2_defaults()`):
//! instance vertex buffers (80-byte stride), one small uniform buffer, 2D and
//! 2D-array textures (atlas pages of 2048 px; the background is clamped to the
//! device's largest texture), a depth-stencil target, no compute shader and no
//! storage buffer.

use anyhow::bail;
use image::RgbaImage;

use crate::frame::{BodySegment, DrawOp, FrameBuilder, SpriteInstance};

pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
/// Frame target and textures. Not sRGB: like osu!stable, colours are blended
/// as they are stored (gamma space); [`crate::present`] keeps that on sRGB
/// views.
pub(crate) const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Motion blur accumulation target.
pub(crate) const ACCUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Vertices per body segment instance: tent (12) + cone (3 x 48).
const BODY_VERTICES: u32 = 12 + 3 * 48;

/// Adapter description, for logs and benchmarks.
#[derive(Debug, Clone)]
pub struct GpuInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub msaa_samples: u32,
}

/// A device and what the renderer may use on it.
pub(crate) struct Context {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: GpuInfo,
    /// The motion blur target ([`ACCUM_FORMAT`]) can be rendered to and
    /// blended (not on every WebGL2 device).
    pub accum_supported: bool,
    /// Largest 2D texture side the device accepts.
    pub max_texture: u32,
}

impl Context {
    pub fn new(adapter: &wgpu::Adapter, device: wgpu::Device, queue: wgpu::Queue) -> Context {
        let ai = adapter.get_info();
        let features = |format| format_features(adapter, &device, format);
        let (color, depth) = (features(COLOR_FORMAT), features(DEPTH_FORMAT));
        let samples =
            if color.flags.sample_count_supported(4) && depth.flags.sample_count_supported(4) {
                4
            } else {
                1
            };
        let accum = features(ACCUM_FORMAT);
        let accum_supported = accum.allowed_usages.contains(
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        ) && accum
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE);
        let max_texture = device.limits().max_texture_dimension_2d;
        Context {
            info: GpuInfo {
                name: ai.name.clone(),
                backend: format!("{:?}", ai.backend),
                device_type: format!("{:?}", ai.device_type),
                msaa_samples: samples,
            },
            device,
            queue,
            accum_supported,
            max_texture,
        }
    }

    pub fn samples(&self) -> u32 {
        self.info.msaa_samples
    }
}

/// What `device` allows for `format`, the way wgpu validates it: the
/// adapter's own capabilities on downlevel backends (WebGL2, GL) or when the
/// device asked for them, WebGPU's guaranteed set otherwise.
fn format_features(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> wgpu::TextureFormatFeatures {
    let adapter_specific = device
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::WEBGPU_TEXTURE_FORMAT_SUPPORT);
    if adapter_specific {
        adapter.get_texture_format_features(format)
    } else {
        format.guaranteed_format_features(device.features())
    }
}

/// Size-dependent render targets.
struct Targets {
    msaa_view: Option<wgpu::TextureView>,
    resolved_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
}

impl Targets {
    fn new(device: &wgpu::Device, width: u32, height: u32, samples: u32) -> Targets {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let resolved = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frame"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
        });
        let resolved_view = resolved.create_view(&Default::default());
        let msaa_view = (samples > 1).then(|| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("frame-msaa"),
                    size,
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: COLOR_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&Default::default())
        });
        let depth_view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("depth"),
                size,
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default());
        Targets {
            msaa_view,
            resolved_view,
            depth_view,
        }
    }
}

pub(crate) struct Gpu {
    pub ctx: Context,
    width: u32,
    height: u32,
    targets: Targets,
    globals_buffer: wgpu::Buffer,
    sprite_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    sprite_pipeline: wgpu::RenderPipeline,
    body_depth_pipeline: wgpu::RenderPipeline,
    body_color_pipeline: wgpu::RenderPipeline,
    reset_pipeline: wgpu::RenderPipeline,
    /// Motion blur (more than one sub-frame per frame).
    accum: Option<Accum>,
    atlas_bind_group: wgpu::BindGroup,
    background_bind_group: wgpu::BindGroup,
    sprite_buffer: wgpu::Buffer,
    segment_buffer: wgpu::Buffer,
    /// Bumped whenever the frame targets are replaced (resize, motion blur
    /// change): bind groups reading [`Gpu::output_view`] must be rebuilt.
    targets_generation: u64,
}

/// Motion blur: sub-frames are added, weighted, into a float target that
/// the packing pass then reads.
struct Accum {
    view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
}

impl Accum {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        resolved_view: &wgpu::TextureView,
        subframes: u32,
    ) -> Accum {
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("motion-blur"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ACCUM_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
            })
            .create_view(&Default::default());
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/accum.wgsl"));
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("motion-blur"),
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
        let mut params = [0u8; 16];
        params[0..4].copy_from_slice(&(1.0 / subframes as f32).to_le_bytes());
        let params = create_buffer_init(
            device,
            queue,
            "motion-blur-weight",
            &params,
            wgpu::BufferUsages::UNIFORM,
        );
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("motion-blur"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(resolved_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("motion-blur"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("motion-blur"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: ACCUM_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: add,
                        alpha: add,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Accum {
            view,
            pipeline,
            bind_group,
        }
    }
}

/// Textures uploaded once.
pub struct Textures<'a> {
    /// `levels[mip][layer]`, premultiplied, all layers the same size.
    pub atlas_levels: Vec<Vec<RgbaImage>>,
    /// Background, premultiplied (opaque).
    pub background: Option<&'a RgbaImage>,
}

impl Gpu {
    /// Frame targets of `width` x `height`, `subframes` motion blur
    /// sub-frames per frame (1 = none; the caller checks
    /// [`Context::accum_supported`]).
    pub fn new(
        ctx: Context,
        width: u32,
        height: u32,
        subframes: u32,
        textures: Textures,
    ) -> anyhow::Result<Gpu> {
        if width == 0 || height == 0 {
            bail!("frame size must not be zero ({width}x{height})");
        }
        check_size(&ctx, width, height)?;
        let device = &ctx.device;
        let queue = &ctx.queue;
        let samples = ctx.samples();
        let targets = Targets::new(device, width, height, samples);

        // Globals uniform.
        let globals_buffer = create_buffer_init(
            device,
            queue,
            "globals",
            &globals(width, height),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let sprite_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sprites"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sprite_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/sprite.wgsl"));
        let body_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/body.wgsl"));

        let sprite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprites"),
            bind_group_layouts: &[Some(&sprite_bgl)],
            immediate_size: 0,
        });
        let body_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bodies"),
            bind_group_layouts: &[Some(&sprite_bgl)],
            immediate_size: 0,
        });

        let premul_blend = wgpu::BlendState {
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
        let multisample = wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        };
        let stencil_face = |compare, pass_op| wgpu::StencilFaceState {
            compare,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op,
        };
        let depth_state =
            |write: bool, compare, stencil_compare, stencil_pass| wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(compare),
                stencil: wgpu::StencilState {
                    front: stencil_face(stencil_compare, stencil_pass),
                    back: stencil_face(stencil_compare, stencil_pass),
                    read_mask: 0xff,
                    write_mask: 0xff,
                },
                bias: wgpu::DepthBiasState::default(),
            };

        let sprite_attrs = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
            5 => Float32, 6 => Uint32, 7 => Uint32, 8 => Uint32
        ];
        let sprite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sprites"),
            layout: Some(&sprite_layout),
            vertex: wgpu::VertexState {
                module: &sprite_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<SpriteInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &sprite_attrs,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(depth_state(
                false,
                wgpu::CompareFunction::Always,
                wgpu::CompareFunction::Always,
                wgpu::StencilOperation::Keep,
            )),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &sprite_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(premul_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let body_attrs = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4
        ];
        let body_vertex = wgpu::VertexState {
            module: &body_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<BodySegment>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &body_attrs,
            })],
        };
        let body_depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("body-depth"),
            layout: Some(&body_layout),
            vertex: body_vertex.clone(),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(depth_state(
                true,
                wgpu::CompareFunction::Less,
                wgpu::CompareFunction::Always,
                wgpu::StencilOperation::Keep,
            )),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &body_shader,
                entry_point: Some("fs_depth"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let body_color_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("body-color"),
            layout: Some(&body_layout),
            vertex: body_vertex,
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(depth_state(
                false,
                wgpu::CompareFunction::Equal,
                wgpu::CompareFunction::NotEqual,
                wgpu::StencilOperation::Replace,
            )),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &body_shader,
                entry_point: Some("fs_color"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(premul_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let reset_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("depth-reset"),
            layout: Some(&body_layout),
            vertex: wgpu::VertexState {
                module: &body_shader,
                entry_point: Some("vs_reset"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(depth_state(
                true,
                wgpu::CompareFunction::Always,
                wgpu::CompareFunction::Always,
                wgpu::StencilOperation::Replace,
            )),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &body_shader,
                entry_point: Some("fs_reset"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let accum = (subframes > 1).then(|| {
            Accum::new(
                device,
                queue,
                width,
                height,
                &targets.resolved_view,
                subframes,
            )
        });

        let sprite_buffer = instance_buffer(
            device,
            "sprites",
            4096 * std::mem::size_of::<SpriteInstance>(),
        );
        let segment_buffer = instance_buffer(
            device,
            "segments",
            4096 * std::mem::size_of::<BodySegment>(),
        );

        let atlas_bind_group = sprite_bind_group(
            &ctx,
            &sprite_bgl,
            &globals_buffer,
            &sampler,
            "atlas",
            &textures.atlas_levels,
        );
        let background_bind_group = background_bind_group(
            &ctx,
            &sprite_bgl,
            &globals_buffer,
            &sampler,
            textures.background,
        );

        Ok(Gpu {
            ctx,
            width,
            height,
            targets,
            globals_buffer,
            sprite_bgl,
            sampler,
            sprite_pipeline,
            body_depth_pipeline,
            body_color_pipeline,
            reset_pipeline,
            accum,
            atlas_bind_group,
            background_bind_group,
            sprite_buffer,
            segment_buffer,
            targets_generation: 0,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn targets_generation(&self) -> u64 {
        self.targets_generation
    }

    /// The finished frame: the motion blur accumulation target, or the
    /// resolved frame. Its texel values are the frame's 8-bit colours (in
    /// gamma space) as `0.0..=1.0`.
    pub fn output_view(&self) -> &wgpu::TextureView {
        self.accum
            .as_ref()
            .map_or(&self.targets.resolved_view, |a| &a.view)
    }

    /// Replace the frame targets: new size and / or number of motion blur
    /// sub-frames.
    pub fn set_targets(&mut self, width: u32, height: u32, subframes: u32) -> anyhow::Result<()> {
        if width == 0 || height == 0 {
            bail!("frame size must not be zero ({width}x{height})");
        }
        check_size(&self.ctx, width, height)?;
        let (device, queue) = (&self.ctx.device, &self.ctx.queue);
        if (width, height) != (self.width, self.height) {
            self.targets = Targets::new(device, width, height, self.ctx.samples());
            queue.write_buffer(&self.globals_buffer, 0, &globals(width, height));
            self.width = width;
            self.height = height;
        }
        self.accum = (subframes > 1).then(|| {
            Accum::new(
                device,
                queue,
                width,
                height,
                &self.targets.resolved_view,
                subframes,
            )
        });
        self.targets_generation += 1;
        Ok(())
    }

    /// Upload a new atlas (`levels[mip][layer]`, premultiplied).
    pub fn set_atlas(&mut self, levels: &[Vec<RgbaImage>]) {
        self.atlas_bind_group = sprite_bind_group(
            &self.ctx,
            &self.sprite_bgl,
            &self.globals_buffer,
            &self.sampler,
            "atlas",
            levels,
        );
    }

    /// Upload a new background (premultiplied, opaque), or none (black).
    pub fn set_background(&mut self, background: Option<&RgbaImage>) {
        self.background_bind_group = background_bind_group(
            &self.ctx,
            &self.sprite_bgl,
            &self.globals_buffer,
            &self.sampler,
            background,
        );
    }

    /// Upload the instances of an output frame's sub-frames (one, or more
    /// under motion blur) and record their render passes; sub-frames are
    /// accumulated when there are several. The frame ends up in
    /// [`Gpu::output_view`].
    pub fn encode_render(&mut self, frames: &[FrameBuilder]) -> wgpu::CommandEncoder {
        let sprite_size = std::mem::size_of::<SpriteInstance>();
        let segment_size = std::mem::size_of::<BodySegment>();
        let sprites: usize = frames.iter().map(|f| f.sprites.len()).sum();
        let segments: usize = frames.iter().map(|f| f.segments.len()).sum();
        if (sprites * sprite_size) as u64 > self.sprite_buffer.size() {
            self.sprite_buffer = instance_buffer(
                &self.ctx.device,
                "sprites",
                (sprites * sprite_size).next_power_of_two(),
            );
        }
        if (segments * segment_size) as u64 > self.segment_buffer.size() {
            self.segment_buffer = instance_buffer(
                &self.ctx.device,
                "segments",
                (segments * segment_size).next_power_of_two(),
            );
        }
        // Each sub-frame's instances go after the previous one's (all writes
        // land before the passes run, so they must not overlap).
        let (mut sprite_at, mut segment_at) = (0u64, 0u64);
        let mut offsets = [(0u64, 0u64); crate::RenderSettings::MAX_MOTION_BLUR as usize];
        for (frame, offset) in frames.iter().zip(offsets.iter_mut()) {
            *offset = (sprite_at, segment_at);
            let sprite_bytes: &[u8] = bytemuck::cast_slice(&frame.sprites);
            let segment_bytes: &[u8] = bytemuck::cast_slice(&frame.segments);
            if !sprite_bytes.is_empty() {
                self.ctx
                    .queue
                    .write_buffer(&self.sprite_buffer, sprite_at, sprite_bytes);
            }
            if !segment_bytes.is_empty() {
                self.ctx
                    .queue
                    .write_buffer(&self.segment_buffer, segment_at, segment_bytes);
            }
            sprite_at += sprite_bytes.len() as u64;
            segment_at += segment_bytes.len() as u64;
        }

        let mut encoder = self
            .ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        for (k, frame) in frames.iter().enumerate() {
            let (sprite_at, segment_at) = offsets[k];
            self.encode_pass(&mut encoder, frame, sprite_at, segment_at);
            if let Some(accum) = &self.accum {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("motion-blur"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &accum.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if k == 0 {
                                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&accum.pipeline);
                pass.set_bind_group(0, &accum.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        encoder
    }

    /// Record the render pass of one (sub-)frame whose instances start at
    /// the given byte offsets.
    fn encode_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameBuilder,
        sprite_at: u64,
        segment_at: u64,
    ) {
        let t = &self.targets;
        let (view, resolve_target, store) = match &t.msaa_view {
            Some(msaa) => (msaa, Some(&t.resolved_view), wgpu::StoreOp::Discard),
            None => (&t.resolved_view, None, wgpu::StoreOp::Store),
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("frame"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &t.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Discard,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        // 0 = sprites, 1 = bodies, 2 = reset.
        let mut current: Option<u8> = None;
        for op in &frame.ops {
            match op {
                DrawOp::Sprites { range, background } => {
                    if current != Some(0) {
                        pass.set_pipeline(&self.sprite_pipeline);
                        pass.set_vertex_buffer(0, self.sprite_buffer.slice(sprite_at..));
                        current = Some(0);
                    }
                    pass.set_bind_group(
                        0,
                        if *background {
                            &self.background_bind_group
                        } else {
                            &self.atlas_bind_group
                        },
                        &[],
                    );
                    pass.draw(0..6, range.clone());
                }
                DrawOp::Body { range, stencil } => {
                    pass.set_bind_group(0, &self.atlas_bind_group, &[]);
                    pass.set_vertex_buffer(0, self.segment_buffer.slice(segment_at..));
                    pass.set_stencil_reference(*stencil);
                    pass.set_pipeline(&self.body_depth_pipeline);
                    pass.draw(0..BODY_VERTICES, range.clone());
                    pass.set_pipeline(&self.body_color_pipeline);
                    pass.draw(0..BODY_VERTICES, range.clone());
                    current = Some(1);
                }
                DrawOp::ResetDepth => {
                    pass.set_bind_group(0, &self.atlas_bind_group, &[]);
                    pass.set_stencil_reference(0);
                    pass.set_pipeline(&self.reset_pipeline);
                    pass.draw(0..3, 0..1);
                    current = Some(2);
                }
            }
        }
    }
}

/// Fail on frames larger than the device's textures.
fn check_size(ctx: &Context, width: u32, height: u32) -> anyhow::Result<()> {
    if width > ctx.max_texture || height > ctx.max_texture {
        bail!(
            "frame size {width}x{height} exceeds the GPU's largest texture ({} px, {})",
            ctx.max_texture,
            ctx.info.name
        );
    }
    Ok(())
}

/// The globals uniform: frame size.
fn globals(width: u32, height: u32) -> [u8; 16] {
    let mut globals = [0u8; 16];
    globals[0..4].copy_from_slice(&(width as f32).to_le_bytes());
    globals[4..8].copy_from_slice(&(height as f32).to_le_bytes());
    globals
}

/// Bind group of the sprite pipelines over a 2D array texture holding
/// `levels[mip][layer]`.
fn sprite_bind_group(
    ctx: &Context,
    layout: &wgpu::BindGroupLayout,
    globals: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
    label: &str,
    levels: &[Vec<RgbaImage>],
) -> wgpu::BindGroup {
    let view = upload_array(&ctx.device, &ctx.queue, label, levels);
    ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Bind group of the background: the image (downscaled when larger than the
/// device's textures), or one black texel.
fn background_bind_group(
    ctx: &Context,
    layout: &wgpu::BindGroupLayout,
    globals: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
    background: Option<&RgbaImage>,
) -> wgpu::BindGroup {
    let max = ctx.max_texture;
    let level = match background {
        Some(bg) if bg.width() > max || bg.height() > max => {
            let k = max as f32 / bg.width().max(bg.height()) as f32;
            let w = ((bg.width() as f32 * k) as u32).clamp(1, max);
            let h = ((bg.height() as f32 * k) as u32).clamp(1, max);
            image::imageops::resize(bg, w, h, image::imageops::FilterType::Triangle)
        }
        Some(bg) => bg.clone(),
        None => RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255])),
    };
    sprite_bind_group(ctx, layout, globals, sampler, "background", &[vec![level]])
}

/// The process's wgpu instance and its adapters, best first: hardware before
/// software, native APIs before GL; `WGPU_ADAPTER_NAME` (substring) and
/// `WGPU_BACKEND` narrow the choice.
///
/// Created once and shared by every renderer: renderers are set up and used
/// from several threads at once (one per video chunk, several renders in the
/// server, the tests in parallel). One instance also saves its setup on every
/// renderer.
///
/// Validation (the Khronos Vulkan validation layer, wgpu's debug labels) is off
/// in every build, debug included, unless `WGPU_VALIDATION=1` / `WGPU_DEBUG=1`
/// ask for it: with devices created and used from several threads at once the
/// layer crashed the process (SIGSEGV in libvulkan, in
/// vkSetDebugUtilsObjectNameEXT), in chunked renders and in the renderer's own
/// parallel tests alike. `wgpu::InstanceFlags::from_build_config()` would turn
/// it on in every debug build where the layer is installed.
///
/// Native only: the browser has one device per page, found asynchronously
/// (see `CanvasRenderer`).
#[cfg(not(target_arch = "wasm32"))]
fn adapters() -> &'static [wgpu::Adapter] {
    use std::sync::OnceLock;
    static ADAPTERS: OnceLock<(wgpu::Instance, Vec<wgpu::Adapter>)> = OnceLock::new();
    let (_instance, adapters) = ADAPTERS.get_or_init(|| {
        let backends =
            wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY | wgpu::Backends::GL);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            flags: wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL.with_env(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let mut adapters = pollster::block_on(instance.enumerate_adapters(backends));
        if let Ok(name) = std::env::var("WGPU_ADAPTER_NAME") {
            let name = name.to_lowercase();
            adapters.retain(|a| a.get_info().name.to_lowercase().contains(&name));
        }
        let rank = |a: &wgpu::Adapter| {
            let i = a.get_info();
            let kind = match i.device_type {
                wgpu::DeviceType::DiscreteGpu => 0,
                wgpu::DeviceType::IntegratedGpu => 1,
                wgpu::DeviceType::VirtualGpu => 2,
                wgpu::DeviceType::Other => 3,
                wgpu::DeviceType::Cpu => 4,
            };
            let api = if i.backend == wgpu::Backend::Gl { 1 } else { 0 };
            (kind, api)
        };
        adapters.sort_by_key(rank);
        (instance, adapters)
    });
    adapters
}

/// Open a device on the best adapter that works (see [`adapters`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_device(width: u32, height: u32) -> anyhow::Result<Context> {
    let mut tried = Vec::new();
    for adapter in adapters() {
        let info = adapter.get_info();
        let limits = adapter.limits();
        if width > limits.max_texture_dimension_2d || height > limits.max_texture_dimension_2d {
            tried.push(format!(
                "{} ({:?}): max texture size {} < {width}x{height}",
                info.name, info.backend, limits.max_texture_dimension_2d
            ));
            continue;
        }
        match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("osu-renderer"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            memory_hints: wgpu::MemoryHints::Performance,
            ..Default::default()
        })) {
            Ok((device, queue)) => return Ok(Context::new(adapter, device, queue)),
            Err(e) => tried.push(format!("{} ({:?}): {e}", info.name, info.backend)),
        }
    }
    if tried.is_empty() {
        bail!("no GPU adapter found (wgpu: Vulkan / Metal / DX12 / GL, software included)");
    }
    bail!(
        "no GPU adapter found that works for {width}x{height}: {}",
        tried.join("; ")
    )
}

/// Native only: the adapters of the process's one wgpu instance (the one
/// every `Renderer` uses; validation off unless `WGPU_VALIDATION=1`), best
/// first: hardware before software, native APIs before GL, narrowed by
/// `WGPU_ADAPTER_NAME` / `WGPU_BACKEND`. For callers that open their own
/// device (e.g. with WebGL2's limits) for `SceneRenderer::from_device`,
/// without a second instance.
#[cfg(not(target_arch = "wasm32"))]
pub fn native_adapters() -> &'static [wgpu::Adapter] {
    adapters()
}

fn instance_buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(256) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(crate) fn create_buffer_init(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    data: &[u8],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: data.len() as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, data);
    buffer
}

/// Upload `levels[mip][layer]` into a 2D array texture and return its view.
fn upload_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    levels: &[Vec<RgbaImage>],
) -> wgpu::TextureView {
    let base = &levels[0][0];
    let layers = levels[0].len() as u32;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: base.width(),
            height: base.height(),
            depth_or_array_layers: layers,
        },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    for (mip, images) in levels.iter().enumerate() {
        for (layer, img) in images.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip as u32,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                img.as_raw(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(img.width() * 4),
                    rows_per_image: Some(img.height()),
                },
                wgpu::Extent3d {
                    width: img.width(),
                    height: img.height(),
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}
