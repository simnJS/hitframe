//! wgpu side: device, offscreen MSAA target, pipelines, per-frame encoding,
//! the RGBA / YUV packing pass and the pipelined readback ring.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, bail};
use image::RgbaImage;

use crate::FrameFormat;
use crate::frame::{BodySegment, DrawOp, FrameBuilder, SpriteInstance};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Motion blur accumulation target.
const ACCUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Vertices per body segment instance: tent (12) + cone (3 x 48).
const BODY_VERTICES: u32 = 12 + 3 * 48;
/// Frames in flight between submission and hand-off to the sink.
const RING: usize = 6;

const MAP_PENDING: u8 = 0;
const MAP_OK: u8 = 1;
const MAP_FAILED: u8 = 2;

struct Slot {
    buffer: wgpu::Buffer,
    pending: Option<(Option<wgpu::SubmissionIndex>, Arc<AtomicU8>)>,
}

/// Adapter description, for logs and benchmarks.
#[derive(Debug, Clone)]
pub struct GpuInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub msaa_samples: u32,
}

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub info: GpuInfo,
    width: u32,
    height: u32,
    msaa_view: Option<wgpu::TextureView>,
    resolved_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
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

/// Motion blur: sub-frames are added, weighted, into a float target that
/// the packing pass then reads.
struct Accum {
    view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
}

/// Textures uploaded once.
pub struct Textures<'a> {
    /// `levels[mip][layer]`, premultiplied, all layers the same size.
    pub atlas_levels: Vec<Vec<RgbaImage>>,
    /// Background, premultiplied (opaque).
    pub background: Option<&'a RgbaImage>,
}

impl Gpu {
    pub fn new(
        width: u32,
        height: u32,
        format: FrameFormat,
        subframes: u32,
        textures: Textures,
    ) -> anyhow::Result<Gpu> {
        if width == 0 || height == 0 {
            bail!("frame size must not be zero ({width}x{height})");
        }
        let (adapter, device, queue) = open_device(width, height)?;
        let ai = adapter.get_info();

        let fmt_features = adapter.get_texture_format_features(COLOR_FORMAT);
        let depth_features = adapter.get_texture_format_features(DEPTH_FORMAT);
        let samples = if fmt_features.flags.sample_count_supported(4)
            && depth_features.flags.sample_count_supported(4)
        {
            4
        } else {
            1
        };
        let info = GpuInfo {
            name: ai.name.clone(),
            backend: format!("{:?}", ai.backend),
            device_type: format!("{:?}", ai.device_type),
            msaa_samples: samples,
        };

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

        // Globals uniform.
        let mut globals = [0u8; 16];
        globals[0..4].copy_from_slice(&(width as f32).to_le_bytes());
        globals[4..8].copy_from_slice(&(height as f32).to_le_bytes());
        let globals_buffer = create_buffer_init(
            &device,
            &queue,
            "globals",
            &globals,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );

        // Atlas and background textures.
        let atlas_view = upload_array(&device, &queue, "atlas", &textures.atlas_levels);
        let bg_levels = match textures.background {
            Some(bg) => vec![vec![bg.clone()]],
            None => vec![vec![RgbaImage::from_pixel(
                1,
                1,
                image::Rgba([0, 0, 0, 255]),
            )]],
        };
        let bg_view = upload_array(&device, &queue, "background", &bg_levels);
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
        let make_sprite_bg = |view: &wgpu::TextureView, label: &str| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &sprite_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: globals_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            })
        };
        let atlas_bind_group = make_sprite_bg(&atlas_view, "atlas");
        let background_bind_group = make_sprite_bg(&bg_view, "background");

        let sprite_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/sprite.wgsl"));
        let body_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/body.wgsl"));
        let convert_shader =
            device.create_shader_module(wgpu::include_wgsl!("shaders/convert.wgsl"));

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
            let view = device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("motion-blur"),
                    size,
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
                &device,
                &queue,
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
                        resource: wgpu::BindingResource::TextureView(&resolved_view),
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
        });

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
                &device,
                &queue,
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
                        resource: wgpu::BindingResource::TextureView(
                            accum.as_ref().map_or(&resolved_view, |a| &a.view),
                        ),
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

        let sprite_buffer = instance_buffer(
            &device,
            "sprites",
            4096 * std::mem::size_of::<SpriteInstance>(),
        );
        let segment_buffer = instance_buffer(
            &device,
            "segments",
            4096 * std::mem::size_of::<BodySegment>(),
        );

        Ok(Gpu {
            device,
            queue,
            info,
            width,
            height,
            msaa_view,
            resolved_view,
            depth_view,
            sprite_pipeline,
            body_depth_pipeline,
            body_color_pipeline,
            reset_pipeline,
            accum,
            atlas_bind_group,
            background_bind_group,
            sprite_buffer,
            segment_buffer,
            yuv_pipeline,
            rgba_pipeline,
            convert_bind_group,
            convert_bind_group_rgba,
            out_buffer,
            format,
            ring,
            ring_next: 0,
            image_staging: None,
        })
    }

    pub fn format(&self) -> FrameFormat {
        self.format
    }

    /// Upload the instances of an output frame's sub-frames (one, or more
    /// under motion blur) and record their render passes; sub-frames are
    /// accumulated when there are several.
    fn encode_render(&mut self, frames: &[FrameBuilder]) -> wgpu::CommandEncoder {
        let sprite_size = std::mem::size_of::<SpriteInstance>();
        let segment_size = std::mem::size_of::<BodySegment>();
        let sprites: usize = frames.iter().map(|f| f.sprites.len()).sum();
        let segments: usize = frames.iter().map(|f| f.segments.len()).sum();
        if (sprites * sprite_size) as u64 > self.sprite_buffer.size() {
            self.sprite_buffer = instance_buffer(
                &self.device,
                "sprites",
                (sprites * sprite_size).next_power_of_two(),
            );
        }
        if (segments * segment_size) as u64 > self.segment_buffer.size() {
            self.segment_buffer = instance_buffer(
                &self.device,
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
                self.queue
                    .write_buffer(&self.sprite_buffer, sprite_at, sprite_bytes);
            }
            if !segment_bytes.is_empty() {
                self.queue
                    .write_buffer(&self.segment_buffer, segment_at, segment_bytes);
            }
            sprite_at += sprite_bytes.len() as u64;
            segment_at += segment_bytes.len() as u64;
        }

        let mut encoder = self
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
        let (view, resolve_target, store) = match &self.msaa_view {
            Some(msaa) => (msaa, Some(&self.resolved_view), wgpu::StoreOp::Discard),
            None => (&self.resolved_view, None, wgpu::StoreOp::Store),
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
                view: &self.depth_view,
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

    /// Submit a frame into the ring. If the ring slot is still holding an
    /// older frame, that frame is handed to `sink` first. Frames reach the
    /// sink in submission order.
    pub fn submit(
        &mut self,
        frame: &[FrameBuilder],
        sink: &mut dyn FnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let slot = self.ring_next;
        self.ring_next = (self.ring_next + 1) % RING;
        self.drain_slot(slot, sink)?;

        let mut encoder = self.encode_render(frame);
        self.encode_convert(&mut encoder, self.format);
        let bytes = padded_bytes(self.format, self.width, self.height);
        encoder.copy_buffer_to_buffer(&self.out_buffer, 0, &self.ring[slot].buffer, 0, bytes);
        let index = self.queue.submit(Some(encoder.finish()));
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
        let _ = self.device.poll(wgpu::PollType::Poll);
        Ok(())
    }

    /// Hand every frame still in flight to `sink`, oldest first.
    pub fn flush(
        &mut self,
        sink: &mut dyn FnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        for k in 0..RING {
            let slot = (self.ring_next + k) % RING;
            self.drain_slot(slot, sink)?;
        }
        Ok(())
    }

    /// Forget frames in flight (after an error).
    pub fn abandon(&mut self) {
        for k in 0..RING {
            if let Some((index, state)) = self.ring[k].pending.take() {
                let _ = self.device.poll(wgpu::PollType::Wait {
                    submission_index: index,
                    timeout: None,
                });
                if state.load(Ordering::Acquire) == MAP_OK {
                    self.ring[k].buffer.unmap();
                }
            }
        }
        self.ring_next = 0;
    }

    fn drain_slot(
        &mut self,
        slot: usize,
        sink: &mut dyn FnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let Some((index, state)) = self.ring[slot].pending.take() else {
            return Ok(());
        };
        wait_mapped(&self.device, index, &state)?;
        let len = self.format.frame_bytes(self.width, self.height) as u64;
        let result = {
            let view = self.ring[slot].buffer.get_mapped_range(..)?;
            sink(&view[..len as usize])
        };
        self.ring[slot].buffer.unmap();
        result
    }

    /// Render a frame and read it back as an RGBA image (synchronous).
    pub fn render_image(&mut self, frame: &[FrameBuilder]) -> anyhow::Result<RgbaImage> {
        let bytes = padded_bytes(FrameFormat::Rgba, self.width, self.height);
        if self.image_staging.is_none() {
            self.image_staging = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("image-readback"),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let mut encoder = self.encode_render(frame);
        self.encode_convert(&mut encoder, FrameFormat::Rgba);
        let staging = self.image_staging.as_ref().unwrap();
        encoder.copy_buffer_to_buffer(&self.out_buffer, 0, staging, 0, bytes);
        let index = self.queue.submit(Some(encoder.finish()));
        let state = Arc::new(AtomicU8::new(MAP_PENDING));
        let s = state.clone();
        staging.map_async(wgpu::MapMode::Read, .., move |r| {
            s.store(
                if r.is_ok() { MAP_OK } else { MAP_FAILED },
                Ordering::Release,
            );
        });
        wait_mapped(&self.device, index, &state)?;
        let data = {
            let view = staging.get_mapped_range(..)?;
            view[..(self.width * self.height * 4) as usize].to_vec()
        };
        staging.unmap();
        RgbaImage::from_raw(self.width, self.height, data).context("frame buffer size")
    }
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
fn adapters() -> &'static [wgpu::Adapter] {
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
fn open_device(
    width: u32,
    height: u32,
) -> anyhow::Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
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
            Ok((device, queue)) => return Ok((adapter.clone(), device, queue)),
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

fn instance_buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(256) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_buffer_init(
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
