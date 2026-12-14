//! Browser canvas GPU renderer built on `wgpu` 31 (WebGPU with WebGL2 fallback).
//!
//! Demonstrates the exact changes `osu-renderer` needs for instant browser playback:
//! - Async adapter/device creation via `wgpu::util::new_instance_with_webgpu_detection`
//! - `wgpu::SurfaceTarget::Canvas(HtmlCanvasElement)` instead of offscreen texture + readback
//! - Dynamic surface format negotiation (`bgra8unorm` / `rgba8unorm`)
//! - Downlevel WebGL2-compatible shaders & limits (no compute shaders or storage buffers)
//! - Batched instanced rendering driven by `requestAnimationFrame`

use std::collections::VecDeque;

use anyhow::{Context, Result, anyhow};
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use image::RgbaImage;
use osu_sim::{EventKind, Judgment, ObjectKind, PLAYFIELD_HEIGHT, PLAYFIELD_WIDTH, Simulation};
use osu_skin::Skin;
use serde::Serialize;
use web_sys::HtmlCanvasElement;

use crate::atlas::{ATLAS_SIZE, AtlasRegion, SkinAtlas};

const MAX_SLIDER_SEGMENTS: usize = 8192;
const MAX_SPRITES: usize = 4096;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ViewportUniform {
    screen: [f32; 4],
    playfield: [f32; 4],
    bg_uv: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct QuadVertex {
    pos: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SliderInstance {
    seg: [f32; 4],
    params: [f32; 4],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SpriteInstance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    xform: [f32; 4],
}

const QUAD_VERTICES: &[QuadVertex] = &[
    QuadVertex { pos: [-1.0, -1.0] },
    QuadVertex { pos: [1.0, -1.0] },
    QuadVertex { pos: [1.0, 1.0] },
    QuadVertex { pos: [-1.0, -1.0] },
    QuadVertex { pos: [1.0, 1.0] },
    QuadVertex { pos: [-1.0, 1.0] },
];

#[derive(Debug, Clone, Serialize)]
pub struct GpuInfo {
    pub backend: String,
    pub adapter_name: String,
    pub adapter_device_type: String,
    pub surface_format: String,
    pub max_texture_dimension_2d: u32,
    pub atlas_bytes: usize,
    pub background_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameMetrics {
    pub draw_calls: u32,
    pub slider_instances: u32,
    pub sprite_instances: u32,
    pub visible_objects: u32,
}

pub struct WgpuCanvasRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    bg_size: (u32, u32),
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    bg_pipeline: wgpu::RenderPipeline,
    bg_tex_bg: wgpu::BindGroup,
    slider_pipeline: wgpu::RenderPipeline,
    sprite_pipeline: wgpu::RenderPipeline,
    atlas_tex_bg: wgpu::BindGroup,
    quad_vb: wgpu::Buffer,
    slider_ib: wgpu::Buffer,
    sprite_ib: wgpu::Buffer,
    atlas: SkinAtlas,
    slider_scratch: Vec<SliderInstance>,
    sprite_scratch: Vec<SpriteInstance>,
    trail: VecDeque<(f64, Vec2)>,
    last_time_ms: f64,
    pub background_dim: f32,
    pub cursor_trail: bool,
    pub gpu_info: GpuInfo,
}

impl WgpuCanvasRenderer {
    /// Initialize wgpu targeting `canvas`. `preferred_backend` may be `"auto"`,
    /// `"webgpu"`, or `"webgl2"`.
    pub async fn new(
        canvas: HtmlCanvasElement,
        skin: &Skin,
        background: Option<&RgbaImage>,
        preferred_backend: &str,
    ) -> Result<Self> {
        let width = canvas.width().max(1);
        let height = canvas.height().max(1);

        let backends = match preferred_backend {
            "webgpu" => wgpu::Backends::BROWSER_WEBGPU,
            "webgl2" | "webgl" | "gl" => wgpu::Backends::GL,
            _ => wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL,
        };

        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = backends;

        let instance = if preferred_backend == "webgl2" || preferred_backend == "webgl" {
            wgpu::Instance::new(desc)
        } else {
            wgpu::util::new_instance_with_webgpu_detection(desc).await
        };

        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|e| anyhow!("create_surface failed: {e}"))?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| anyhow!("request_adapter failed ({preferred_backend}): {e}"))?;

        let info = adapter.get_info();
        let adapter_limits = adapter.limits();
        let required_limits =
            wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter_limits.clone());

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("osu-wasm-player-device"),
                required_features: wgpu::Features::empty(),
                required_limits,
                ..Default::default()
            })
            .await
            .map_err(|e| anyhow!("request_device failed: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        // Prefer non-sRGB formats so our skin textures (which are authored in sRGB space
        // and blended in sRGB like osu!stable) match expected brightness on both WebGPU & WebGL2.
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.has_srgb_suffix())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| anyhow!("surface has no supported formats"))?;

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Opaque),
            view_formats: vec![],
        };
        surface.configure(&device, &config);

        // Pack skin textures into 2048x2048 RGBA atlas.
        let atlas = SkinAtlas::build(skin);
        let atlas_tex = upload_rgba_texture(&device, &queue, "skin-atlas", &atlas.image);
        let atlas_view = atlas_tex.create_view(&wgpu::TextureViewDescriptor::default());

        // Background texture (1x1 dark fallback if beatmap has no background).
        let fallback_bg = RgbaImage::from_pixel(2, 2, image::Rgba([14, 16, 26, 255]));
        let bg_img = background.unwrap_or(&fallback_bg);
        let bg_size = (bg_img.width().max(1), bg_img.height().max(1));
        let bg_tex = upload_rgba_texture(&device, &queue, "beatmap-bg", bg_img);
        let bg_view = bg_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniform-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tex-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport-uniform"),
            size: std::mem::size_of::<ViewportUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uniform-bg"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let bg_tex_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bg-tex-bg"),
            layout: &tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&bg_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let atlas_tex_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("atlas-tex-bg"),
            layout: &tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("osu-shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders.wgsl").into()),
        });

        let tex_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tex-pipeline-layout"),
            bind_group_layouts: &[Some(&uniform_bgl), Some(&tex_bgl)],
            immediate_size: 0,
        });

        let slider_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("slider-pipeline-layout"),
                bind_group_layouts: &[Some(&uniform_bgl)],
                immediate_size: 0,
            });

        let alpha_blend = Some(wgpu::BlendState::ALPHA_BLENDING);

        let bg_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("bg-pipeline"),
            layout: Some(&tex_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_bg"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_bg"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let quad_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<QuadVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            }],
        };

        let slider_inst_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SliderInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let slider_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("slider-pipeline"),
            layout: Some(&slider_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_slider"),
                buffers: &[Some(quad_layout.clone()), Some(slider_inst_layout)],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_slider"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: alpha_blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let sprite_inst_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SpriteInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let sprite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sprite-pipeline"),
            layout: Some(&tex_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sprite"),
                buffers: &[Some(quad_layout), Some(sprite_inst_layout)],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sprite"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: alpha_blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let quad_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("quad-vb"),
            size: std::mem::size_of_val(QUAD_VERTICES) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&quad_vb, 0, bytemuck::cast_slice(QUAD_VERTICES));

        let slider_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("slider-ib"),
            size: (MAX_SLIDER_SEGMENTS * std::mem::size_of::<SliderInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sprite_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sprite-ib"),
            size: (MAX_SPRITES * std::mem::size_of::<SpriteInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let gpu_info = GpuInfo {
            backend: format!("{:?}", info.backend),
            adapter_name: info.name,
            adapter_device_type: format!("{:?}", info.device_type),
            surface_format: format!("{surface_format:?}"),
            max_texture_dimension_2d: adapter_limits.max_texture_dimension_2d,
            atlas_bytes: (ATLAS_SIZE * ATLAS_SIZE * 4) as usize,
            background_bytes: bg_img.as_raw().len(),
        };

        Ok(Self {
            surface,
            device,
            queue,
            config,
            bg_size,
            uniform_buf,
            uniform_bg,
            bg_pipeline,
            bg_tex_bg,
            slider_pipeline,
            sprite_pipeline,
            atlas_tex_bg,
            quad_vb,
            slider_ib,
            sprite_ib,
            atlas,
            slider_scratch: Vec::with_capacity(512),
            sprite_scratch: Vec::with_capacity(512),
            trail: VecDeque::with_capacity(64),
            last_time_ms: -1e9,
            background_dim: 0.78,
            cursor_trail: true,
            gpu_info,
        })
    }

    pub fn skin_texture_stats(&self) -> (usize, usize) {
        (
            self.atlas.source_texture_count,
            self.atlas.source_texture_bytes,
        )
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.config.width != w || self.config.height != h {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&self.device, &self.config);
        }
    }

    pub fn reset_trail(&mut self) {
        self.trail.clear();
        self.last_time_ms = -1e9;
    }

    /// Render the playfield at `map_time_ms` straight onto the canvas surface.
    pub fn render(
        &mut self,
        sim: &Simulation,
        skin: &Skin,
        map_time_ms: f64,
    ) -> Result<FrameMetrics> {
        let w = self.config.width as f32;
        let h = self.config.height as f32;

        // Playfield layout (80% height, centered with osu! slight downward shift).
        let scale = (h * 0.80 / PLAYFIELD_HEIGHT).min(w * 0.85 / PLAYFIELD_WIDTH);
        let origin_x = (w - PLAYFIELD_WIDTH * scale) * 0.5;
        let origin_y = (h - PLAYFIELD_HEIGHT * scale) * 0.52;

        // Cover-fit background UVs.
        let canvas_ar = w / h.max(1.0);
        let bg_ar = self.bg_size.0 as f32 / self.bg_size.1.max(1) as f32;
        let (uv_sx, uv_sy, uv_ox, uv_oy) = if canvas_ar > bg_ar {
            let sy = bg_ar / canvas_ar;
            (1.0, sy, 0.0, (1.0 - sy) * 0.5)
        } else {
            let sx = canvas_ar / bg_ar;
            (sx, 1.0, (1.0 - sx) * 0.5, 0.0)
        };

        // Lift dim smoothly during breaks.
        let in_break = sim
            .info
            .breaks
            .iter()
            .any(|(a, b)| map_time_ms >= *a && map_time_ms <= *b);
        let dim = if in_break {
            self.background_dim * 0.45
        } else {
            self.background_dim
        };

        let uniform = ViewportUniform {
            screen: [w, h, dim, 0.0],
            playfield: [origin_x, origin_y, scale, 0.0],
            bg_uv: [uv_sx, uv_sy, uv_ox, uv_oy],
        };
        self.queue
            .write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniform));

        self.slider_scratch.clear();
        self.sprite_scratch.clear();

        let visible_objects = self.build_frame_instances(sim, skin, map_time_ms);

        // Acquire swapchain frame from the browser canvas surface.
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(FrameMetrics {
                    draw_calls: 0,
                    slider_instances: 0,
                    sprite_instances: 0,
                    visible_objects,
                });
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => {
                return Ok(FrameMetrics {
                    draw_calls: 0,
                    slider_instances: 0,
                    sprite_instances: 0,
                    visible_objects,
                });
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let slider_count = self.slider_scratch.len().min(MAX_SLIDER_SEGMENTS);
        let sprite_count = self.sprite_scratch.len().min(MAX_SPRITES);

        if slider_count > 0 {
            self.queue.write_buffer(
                &self.slider_ib,
                0,
                bytemuck::cast_slice(&self.slider_scratch[..slider_count]),
            );
        }
        if sprite_count > 0 {
            self.queue.write_buffer(
                &self.sprite_ib,
                0,
                bytemuck::cast_slice(&self.sprite_scratch[..sprite_count]),
            );
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame-encoder"),
            });

        let mut draw_calls = 0u32;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("playfield-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.04,
                            g: 0.05,
                            b: 0.08,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });

            // 1. Background
            pass.set_pipeline(&self.bg_pipeline);
            pass.set_bind_group(0, &self.uniform_bg, &[]);
            pass.set_bind_group(1, &self.bg_tex_bg, &[]);
            pass.draw(0..3, 0..1);
            draw_calls += 1;

            // 2. Slider bodies (SDF capsules)
            if slider_count > 0 {
                pass.set_pipeline(&self.slider_pipeline);
                pass.set_bind_group(0, &self.uniform_bg, &[]);
                pass.set_vertex_buffer(0, self.quad_vb.slice(..));
                pass.set_vertex_buffer(1, self.slider_ib.slice(..));
                pass.draw(0..6, 0..slider_count as u32);
                draw_calls += 1;
            }

            // 3. Textured gameplay sprites (circles, overlays, numbers, arrows, judgments, cursor)
            if sprite_count > 0 {
                pass.set_pipeline(&self.sprite_pipeline);
                pass.set_bind_group(0, &self.uniform_bg, &[]);
                pass.set_bind_group(1, &self.atlas_tex_bg, &[]);
                pass.set_vertex_buffer(0, self.quad_vb.slice(..));
                pass.set_vertex_buffer(1, self.sprite_ib.slice(..));
                pass.draw(0..6, 0..sprite_count as u32);
                draw_calls += 1;
            }
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);

        Ok(FrameMetrics {
            draw_calls,
            slider_instances: slider_count as u32,
            sprite_instances: sprite_count as u32,
            visible_objects,
        })
    }

    fn build_frame_instances(&mut self, sim: &Simulation, skin: &Skin, t: f64) -> u32 {
        let diff = &sim.difficulty;
        let radius = diff.radius;
        let diameter = radius * 2.0;
        let preempt = diff.preempt;
        let fade_in = diff.fade_in.max(1.0);
        let fade_out_ms = 240.0;
        let hidden = sim.mods.hd();

        let combo_colors: &[[u8; 3]] = if !sim.info.combo_colors.is_empty() {
            &sim.info.combo_colors
        } else {
            skin.combo_colors()
        };
        let border_rgb = sim.info.slider_border.unwrap_or(skin.ini.slider_border);
        let border_color = [
            border_rgb[0] as f32 / 255.0,
            border_rgb[1] as f32 / 255.0,
            border_rgb[2] as f32 / 255.0,
            1.0,
        ];

        // Subtle playfield frame lines (using solid white region in atlas).
        if let Some(white) = self.atlas.get("__white") {
            let line_col = [1.0, 1.0, 1.0, 0.09];
            let lw = 1.5;
            // Top, bottom, left, right edges of 512x384 playfield.
            self.push_sprite(
                Vec2::new(PLAYFIELD_WIDTH * 0.5, 0.0),
                Vec2::new(PLAYFIELD_WIDTH, lw),
                white,
                line_col,
                0.0,
            );
            self.push_sprite(
                Vec2::new(PLAYFIELD_WIDTH * 0.5, PLAYFIELD_HEIGHT),
                Vec2::new(PLAYFIELD_WIDTH, lw),
                white,
                line_col,
                0.0,
            );
            self.push_sprite(
                Vec2::new(0.0, PLAYFIELD_HEIGHT * 0.5),
                Vec2::new(lw, PLAYFIELD_HEIGHT),
                white,
                line_col,
                0.0,
            );
            self.push_sprite(
                Vec2::new(PLAYFIELD_WIDTH, PLAYFIELD_HEIGHT * 0.5),
                Vec2::new(lw, PLAYFIELD_HEIGHT),
                white,
                line_col,
                0.0,
            );
        }

        // Find visible window of hit objects.
        let first_idx = sim
            .objects
            .partition_point(|o| o.end_time + fade_out_ms < t - 2000.0);
        let mut visible_indices: Vec<usize> = Vec::with_capacity(64);
        for (i, obj) in sim.objects.iter().enumerate().skip(first_idx) {
            if obj.start_time - preempt > t {
                break;
            }
            if obj.end_time + fade_out_ms >= t {
                visible_indices.push(i);
            }
        }

        // Follow points between consecutive objects in the same combo.
        if let Some(fp_reg) = self.atlas.get("followpoint") {
            for &idx in &visible_indices {
                if idx == 0 {
                    continue;
                }
                let curr = &sim.objects[idx];
                if curr.new_combo {
                    continue;
                }
                let prev = &sim.objects[idx - 1];
                if prev.is_spinner() || curr.is_spinner() {
                    continue;
                }
                let dist = prev.end_pos.distance(curr.pos);
                if dist < 48.0 {
                    continue;
                }
                let span_t = (curr.start_time - prev.end_time).max(1.0);
                let step = 32.0f32;
                let dir = (curr.pos - prev.end_pos) / dist;
                let angle = dir.y.atan2(dir.x);
                let mut d = step;
                while d < dist - step {
                    let frac = (d / dist) as f64;
                    let fade_in_t = prev.end_time + frac * span_t - preempt * 0.8;
                    let fade_out_t = prev.end_time + frac * span_t;
                    if t >= fade_in_t && t <= fade_out_t + 120.0 {
                        let a_in = ((t - fade_in_t) / 200.0).clamp(0.0, 1.0);
                        let a_out = (1.0 - (t - fade_out_t) / 120.0).clamp(0.0, 1.0);
                        let alpha = (a_in * a_out) as f32 * 0.65;
                        if alpha > 0.02 {
                            self.push_sprite(
                                prev.end_pos + dir * d,
                                Vec2::splat(10.0),
                                fp_reg,
                                [1.0, 1.0, 1.0, alpha],
                                angle,
                            );
                        }
                    }
                    d += step;
                }
            }
        }

        // Draw back-to-front (later objects underneath earlier objects, matching osu!).
        for &idx in visible_indices.iter().rev() {
            let obj = &sim.objects[idx];
            let res = sim.results.get(idx);
            let rgb = combo_colors[obj.combo_color_index % combo_colors.len().max(1)];
            let tint = [
                rgb[0] as f32 / 255.0,
                rgb[1] as f32 / 255.0,
                rgb[2] as f32 / 255.0,
            ];

            // Opacity & hit-explosion scale.
            let appear_t = obj.start_time - preempt;
            let base_in = ((t - appear_t) / fade_in).clamp(0.0, 1.0) as f32;
            let mut opacity = base_in;
            let mut scale_mult = 1.0f32;

            if hidden {
                let hd_fade_start = appear_t + preempt * 0.4;
                let hd_fade_end = appear_t + preempt * 0.7;
                if t > hd_fade_start {
                    opacity *= (1.0 - (t - hd_fade_start) / (hd_fade_end - hd_fade_start))
                        .clamp(0.0, 1.0) as f32;
                }
            }

            if obj.is_circle() {
                if let Some(r) = res {
                    if let Some(ht) = r.hit_time
                        && t >= ht
                    {
                        let p = ((t - ht) / fade_out_ms).clamp(0.0, 1.0) as f32;
                        opacity *= 1.0 - p;
                        scale_mult = 1.0 + 0.4 * p;
                    } else if t > obj.start_time {
                        let p = ((t - obj.start_time) / (diff.window_50 + 100.0)).clamp(0.0, 1.0)
                            as f32;
                        opacity *= 1.0 - p;
                    }
                }
            } else if t > obj.end_time {
                let p = ((t - obj.end_time) / fade_out_ms).clamp(0.0, 1.0) as f32;
                opacity *= 1.0 - p;
            }

            if opacity <= 0.01 {
                continue;
            }

            match &obj.kind {
                ObjectKind::Circle => {
                    self.push_hitcircle(
                        obj.pos,
                        diameter * scale_mult,
                        tint,
                        opacity,
                        obj.combo_number,
                    );
                    if !hidden && t < obj.start_time {
                        self.push_approach_circle(
                            obj.pos,
                            diameter,
                            tint,
                            opacity,
                            ((obj.start_time - t) / preempt).clamp(0.0, 1.0) as f32,
                        );
                    }
                }
                ObjectKind::Slider(sd) => {
                    // Slider body: border pass then inner track pass.
                    let track_rgb = sim
                        .info
                        .slider_track_override
                        .or(skin.ini.slider_track_override)
                        .map(|c| {
                            [
                                c[0] as f32 / 255.0,
                                c[1] as f32 / 255.0,
                                c[2] as f32 / 255.0,
                            ]
                        })
                        .unwrap_or([tint[0] * 0.25, tint[1] * 0.25, tint[2] * 0.25]);

                    let border_r = radius * 0.94;
                    let inner_r = radius * 0.80;

                    for w in sd.path.windows(2) {
                        self.slider_scratch.push(SliderInstance {
                            seg: [w[0].x, w[0].y, w[1].x, w[1].y],
                            params: [border_r, 0.14, opacity, 0.0],
                            color: border_color,
                        });
                    }
                    for w in sd.path.windows(2) {
                        self.slider_scratch.push(SliderInstance {
                            seg: [w[0].x, w[0].y, w[1].x, w[1].y],
                            params: [inner_r, 0.0, opacity, 1.0],
                            color: [track_rgb[0], track_rgb[1], track_rgb[2], 1.0],
                        });
                    }

                    // Slider ticks.
                    if let Some(tick_reg) = self.atlas.get("sliderscorepoint") {
                        let current_span = if t > obj.start_time && sd.span_duration > 0.0 {
                            ((t - obj.start_time) / sd.span_duration).floor() as u32
                        } else {
                            0
                        };
                        for tick in &sd.ticks {
                            if tick.span == current_span && tick.time >= t - 20.0 {
                                self.push_sprite(
                                    tick.pos,
                                    Vec2::splat(radius * 0.34),
                                    tick_reg,
                                    [1.0, 1.0, 1.0, opacity * 0.9],
                                    0.0,
                                );
                            }
                        }
                    }

                    // Reverse arrows when spans > 1.
                    if sd.spans > 1
                        && sd.path.len() >= 2
                        && let Some(arr_reg) = self.atlas.get("reversearrow")
                    {
                        let current_span = if t > obj.start_time && sd.span_duration > 0.0 {
                            ((t - obj.start_time) / sd.span_duration).floor() as u32
                        } else {
                            0
                        };
                        if current_span + 1 < sd.spans {
                            let (pos, prev_pt) = if current_span % 2 == 0 {
                                (sd.path[sd.path.len() - 1], sd.path[sd.path.len() - 2])
                            } else {
                                (sd.path[0], sd.path[1])
                            };
                            let dir = prev_pt - pos;
                            let angle = dir.y.atan2(dir.x);
                            let pulse = 1.0 + 0.08 * ((t * 0.015).sin() as f32);
                            self.push_sprite(
                                pos,
                                Vec2::splat(diameter * 0.55 * pulse),
                                arr_reg,
                                [1.0, 1.0, 1.0, opacity],
                                angle,
                            );
                        }
                    }

                    // Slider head (fades out once hit or past start_time).
                    let head_alpha = if let Some(ht) = res.and_then(|r| r.hit_time)
                        && t >= ht
                    {
                        opacity * (1.0 - ((t - ht) / 140.0).clamp(0.0, 1.0) as f32)
                    } else if t > obj.start_time {
                        opacity * (1.0 - ((t - obj.start_time) / 140.0).clamp(0.0, 1.0) as f32)
                    } else {
                        opacity
                    };
                    if head_alpha > 0.02 {
                        self.push_hitcircle(obj.pos, diameter, tint, head_alpha, obj.combo_number);
                    }
                    if !hidden && t < obj.start_time {
                        self.push_approach_circle(
                            obj.pos,
                            diameter,
                            tint,
                            opacity,
                            ((obj.start_time - t) / preempt).clamp(0.0, 1.0) as f32,
                        );
                    }

                    // Slider ball + follow circle during active duration.
                    if t >= obj.start_time && t <= obj.end_time {
                        let ball_pos = sd.ball_position(obj.start_time, t);
                        let tracked = res
                            .and_then(|r| r.slider.as_ref())
                            .is_some_and(|sr| sr.tracking.iter().any(|(a, b)| t >= *a && t <= *b));
                        if tracked && let Some(fc_reg) = self.atlas.get("sliderfollowcircle") {
                            self.push_sprite(
                                ball_pos,
                                Vec2::splat(diameter * 2.1),
                                fc_reg,
                                [1.0, 1.0, 1.0, 0.85],
                                0.0,
                            );
                        }
                        if let Some(ball_reg) = self.atlas.get("sliderb0") {
                            self.push_sprite(
                                ball_pos,
                                Vec2::splat(diameter * 0.96),
                                ball_reg,
                                [1.0, 1.0, 1.0, 1.0],
                                0.0,
                            );
                        }
                    }
                }
                ObjectKind::Spinner => {
                    if t >= obj.start_time && t <= obj.end_time {
                        let rem = ((obj.end_time - t) / (obj.end_time - obj.start_time).max(1.0))
                            .clamp(0.0, 1.0) as f32;
                        if let Some(ac_reg) = self.atlas.get("approachcircle") {
                            self.push_sprite(
                                obj.pos,
                                Vec2::splat(340.0 * rem.max(0.1)),
                                ac_reg,
                                [0.7, 0.88, 1.0, 0.85],
                                (t * 0.008) as f32,
                            );
                        }
                    }
                }
            }
        }

        // Judgment bursts (300/100/50/miss) from the last 550 ms.
        let ev_start = sim.events.partition_point(|e| e.time < t - 550.0);
        for ev in &sim.events[ev_start..] {
            if ev.time > t {
                break;
            }
            let age = (t - ev.time) as f32;
            if let EventKind::Judgment(j) = ev.kind {
                let name = match j {
                    Judgment::Great => "hit300",
                    Judgment::Ok => "hit100",
                    Judgment::Meh => "hit50",
                    Judgment::Miss => "hit0",
                };
                if let Some(reg) = self.atlas.get(name) {
                    let frac = (age / 550.0).clamp(0.0, 1.0);
                    let alpha = if frac < 0.18 {
                        frac / 0.18
                    } else {
                        1.0 - (frac - 0.18) / 0.82
                    };
                    let pop = if frac < 0.15 {
                        0.7 + 0.45 * (frac / 0.15)
                    } else {
                        1.15 - 0.15 * ((frac - 0.15) / 0.85)
                    };
                    let aspect = reg.logical_size[0] / reg.logical_size[1].max(1.0);
                    let h = radius * 1.1 * pop;
                    let drop = if j == Judgment::Miss {
                        frac * 18.0
                    } else {
                        0.0
                    };
                    self.push_sprite(
                        ev.pos + Vec2::new(0.0, drop),
                        Vec2::new(h * aspect, h),
                        reg,
                        [1.0, 1.0, 1.0, alpha],
                        0.0,
                    );
                }
            }
        }

        // Cursor trail & cursor.
        let cursor = sim.cursor_at(t);
        if (t - self.last_time_ms).abs() > 250.0 {
            self.trail.clear();
        }
        self.last_time_ms = t;
        if self.cursor_trail {
            self.trail.push_back((t, cursor.pos));
            while let Some(&(ts, _)) = self.trail.front() {
                if t - ts > 160.0 || self.trail.len() > 36 {
                    self.trail.pop_front();
                } else {
                    break;
                }
            }
            if let Some(trail_reg) = self.atlas.get("cursortrail") {
                for i in 0..self.trail.len() {
                    let (ts, pos) = self.trail[i];
                    let age = ((t - ts) / 160.0).clamp(0.0, 1.0) as f32;
                    let a = (1.0 - age) * 0.55;
                    self.push_sprite(
                        pos,
                        Vec2::splat(26.0 * (1.0 - age * 0.3)),
                        trail_reg,
                        [1.0, 1.0, 1.0, a],
                        0.0,
                    );
                }
            }
        }
        if let Some(cur_reg) = self.atlas.get("cursor") {
            let expand = if cursor.keys.any() && skin.ini.cursor_expand {
                1.24
            } else {
                1.0
            };
            self.push_sprite(
                cursor.pos,
                Vec2::splat(34.0 * expand),
                cur_reg,
                [1.0, 1.0, 1.0, 1.0],
                0.0,
            );
        }

        visible_indices.len() as u32
    }

    fn push_hitcircle(
        &mut self,
        pos: Vec2,
        diameter: f32,
        tint: [f32; 3],
        opacity: f32,
        combo_num: u32,
    ) {
        if let Some(hc) = self.atlas.get("hitcircle") {
            self.push_sprite(
                pos,
                Vec2::splat(diameter),
                hc,
                [tint[0], tint[1], tint[2], opacity],
                0.0,
            );
        }
        if let Some(ov) = self.atlas.get("hitcircleoverlay") {
            self.push_sprite(
                pos,
                Vec2::splat(diameter * 1.04),
                ov,
                [1.0, 1.0, 1.0, opacity],
                0.0,
            );
        }
        // Combo number digits (`default-0`..`default-9`).
        let digits = combo_num.to_string();
        let digit_h = diameter * 0.44;
        let digit_w = digit_h * 0.68;
        let total_w = digit_w * digits.len() as f32;
        let start_x = pos.x - total_w * 0.5 + digit_w * 0.5;
        for (i, ch) in digits.chars().enumerate() {
            let key = format!("default-{ch}");
            if let Some(reg) = self.atlas.get(&key) {
                self.push_sprite(
                    Vec2::new(start_x + i as f32 * digit_w, pos.y),
                    Vec2::new(digit_w, digit_h),
                    reg,
                    [1.0, 1.0, 1.0, opacity],
                    0.0,
                );
            }
        }
    }

    fn push_approach_circle(
        &mut self,
        pos: Vec2,
        diameter: f32,
        tint: [f32; 3],
        opacity: f32,
        remaining_frac: f32,
    ) {
        if let Some(ac) = self.atlas.get("approachcircle") {
            let ac_scale = 1.0 + 3.0 * remaining_frac;
            self.push_sprite(
                pos,
                Vec2::splat(diameter * ac_scale),
                ac,
                [tint[0], tint[1], tint[2], (opacity * 0.9).min(0.95)],
                0.0,
            );
        }
    }

    fn push_sprite(
        &mut self,
        pos: Vec2,
        size: Vec2,
        region: AtlasRegion,
        color: [f32; 4],
        rotation: f32,
    ) {
        self.sprite_scratch.push(SpriteInstance {
            rect: [pos.x, pos.y, size.x, size.y],
            uv: region.uv,
            color,
            xform: [rotation, 0.0, 0.0, 0.0],
        });
    }
}

fn upload_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    img: &RgbaImage,
) -> wgpu::Texture {
    let size = wgpu::Extent3d {
        width: img.width().max(1),
        height: img.height().max(1),
        depth_or_array_layers: 1,
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        img.as_raw(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * img.width()),
            rows_per_image: Some(img.height()),
        },
        size,
    );
    tex
}

pub fn decode_background(bytes: &[u8]) -> Result<RgbaImage> {
    let img = image::load_from_memory(bytes)
        .context("failed to decode background image")?
        .to_rgba8();
    // Clamp to 2048px max dimension so WebGL2 downlevel devices never reject it.
    if img.width() > 2048 || img.height() > 2048 {
        let resized = image::imageops::resize(
            &img,
            img.width().min(2048),
            img.height().min(2048),
            image::imageops::FilterType::Triangle,
        );
        Ok(resized)
    } else {
        Ok(img)
    }
}
