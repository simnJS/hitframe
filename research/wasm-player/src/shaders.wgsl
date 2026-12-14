// Shared WGSL shaders for both WebGPU and WebGL2 (via naga GLSL ES 3.00).
// Uses only uniform buffers, vertex/instance buffers, and 2D texture sampling
// so it fits comfortably inside wgpu's downlevel WebGL2 limits.

struct ViewportUniform {
    // [canvas_width, canvas_height, dim_alpha, unused]
    screen: vec4<f32>,
    // [playfield_origin_x, playfield_origin_y, playfield_scale, unused]
    playfield: vec4<f32>,
    // Background cover transform: [uv_scale_x, uv_scale_y, uv_offset_x, uv_offset_y]
    bg_uv: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_view: ViewportUniform;

// ---------------------------------------------------------------------------
// Pass 1: Background fullscreen triangle with dim overlay
// ---------------------------------------------------------------------------

@group(1) @binding(0)
var t_bg: texture_2d<f32>;
@group(1) @binding(1)
var s_linear: sampler;

struct BgOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_bg(@builtin(vertex_index) vid: u32) -> BgOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>( 3.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let p = positions[vid];
    let uv01 = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    var out: BgOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = uv01 * u_view.bg_uv.xy + u_view.bg_uv.zw;
    return out;
}

@fragment
fn fs_bg(in: BgOut) -> @location(0) vec4<f32> {
    let texel = textureSample(t_bg, s_linear, in.uv);
    let brightness = 1.0 - clamp(u_view.screen.z, 0.0, 1.0);
    return vec4<f32>(texel.rgb * brightness, 1.0);
}

// ---------------------------------------------------------------------------
// Pass 2: Instanced SDF capsule segments for slider bodies (border + track)
// ---------------------------------------------------------------------------

struct SliderInstance {
    // Segment endpoints in osu! playfield pixels: (ax, ay, bx, by)
    @location(1) seg: vec4<f32>,
    // [radius_osu, border_frac, opacity, mode (0 = border pass, 1 = track pass)]
    @location(2) params: vec4<f32>,
    // RGBA color
    @location(3) color: vec4<f32>,
};

struct SliderOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local_px: vec2<f32>,
    @location(1) half_len: f32,
    @location(2) radius: f32,
    @location(3) color: vec4<f32>,
};

@vertex
fn vs_slider(
    @location(0) quad: vec2<f32>,
    inst: SliderInstance,
) -> SliderOut {
    let a = inst.seg.xy;
    let b = inst.seg.zw;
    let d = b - a;
    let len = length(d);
    let dir = select(vec2<f32>(1.0, 0.0), d / len, len > 0.001);
    let perp = vec2<f32>(-dir.y, dir.x);

    let radius = inst.params.x;
    let pad = radius + 2.0;
    let half_len = len * 0.5;
    let mid = (a + b) * 0.5;

    let lx = quad.x * (half_len + pad);
    let ly = quad.y * pad;
    let osu_pos = mid + dir * lx + perp * ly;

    let screen_pos = u_view.playfield.xy + osu_pos * u_view.playfield.z;
    let ndc = vec2<f32>(
        (screen_pos.x / u_view.screen.x) * 2.0 - 1.0,
        1.0 - (screen_pos.y / u_view.screen.y) * 2.0,
    );

    var out: SliderOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.local_px = vec2<f32>(lx, ly);
    out.half_len = half_len;
    out.radius = radius;
    out.color = vec4<f32>(inst.color.rgb, inst.color.a * inst.params.z);
    return out;
}

@fragment
fn fs_slider(in: SliderOut) -> @location(0) vec4<f32> {
    // Signed distance to centered horizontal capsule of half-length `half_len`.
    let qx = max(abs(in.local_px.x) - in.half_len, 0.0);
    let dist = length(vec2<f32>(qx, in.local_px.y)) - in.radius;
    let aa = max(1.2 / max(u_view.playfield.z, 0.25), 0.35);
    let cov = 1.0 - smoothstep(-aa, aa, dist);
    if cov <= 0.002 {
        discard;
    }
    return vec4<f32>(in.color.rgb, in.color.a * cov);
}

// ---------------------------------------------------------------------------
// Pass 3: Instanced textured sprites from the osu-skin atlas
// ---------------------------------------------------------------------------

@group(1) @binding(0)
var t_atlas: texture_2d<f32>;
@group(1) @binding(1)
var s_atlas: sampler;

struct SpriteInstance {
    // [center_x, center_y, size_w, size_h] in screen pixels (or osu px if flagged)
    @location(1) rect: vec4<f32>,
    // [u0, v0, u1, v1]
    @location(2) uv: vec4<f32>,
    // RGBA tint & opacity
    @location(3) color: vec4<f32>,
    // [rotation_rad, is_screen_space (0 = osu px, 1 = screen px), 0, 0]
    @location(4) xform: vec4<f32>,
};

struct SpriteOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_sprite(
    @location(0) quad: vec2<f32>,
    inst: SpriteInstance,
) -> SpriteOut {
    let c = cos(inst.xform.x);
    let s = sin(inst.xform.x);
    let local = quad * (inst.rect.zw * 0.5);
    let rot = vec2<f32>(
        local.x * c - local.y * s,
        local.x * s + local.y * c,
    );

    let pos_px = select(
        u_view.playfield.xy + (inst.rect.xy + rot) * u_view.playfield.z,
        inst.rect.xy + rot,
        inst.xform.y > 0.5,
    );

    let ndc = vec2<f32>(
        (pos_px.x / u_view.screen.x) * 2.0 - 1.0,
        1.0 - (pos_px.y / u_view.screen.y) * 2.0,
    );

    let uv01 = quad * 0.5 + 0.5;
    let uv = mix(inst.uv.xy, inst.uv.zw, uv01);

    var out: SpriteOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = uv;
    out.color = inst.color;
    return out;
}

@fragment
fn fs_sprite(in: SpriteOut) -> @location(0) vec4<f32> {
    let texel = textureSample(t_atlas, s_atlas, in.uv);
    let out_a = texel.a * in.color.a;
    if out_a <= 0.002 {
        discard;
    }
    return vec4<f32>(texel.rgb * in.color.rgb, out_a);
}
