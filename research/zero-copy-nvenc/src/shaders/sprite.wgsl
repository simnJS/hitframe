// Instanced textured quads, premultiplied alpha. Additive sprites output
// alpha 0 so the same premultiplied blend adds them.

struct Globals {
    screen: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var tex: texture_2d_array<f32>;
@group(0) @binding(1) var samp: sampler;
@group(1) @binding(0) var<uniform> g: Globals;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) layer: u32,
    @location(3) @interpolate(flat) flags: u32,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vi: u32,
    @location(0) center: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    @location(2) uv: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) rotation: f32,
    @location(5) layer: u32,
    @location(6) flags: u32,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let local = c * half_size;
    let s = sin(rotation);
    let k = cos(rotation);
    let px = center + vec2<f32>(local.x * k - local.y * s, local.x * s + local.y * k);
    var out: VsOut;
    out.pos = vec4<f32>(px.x / g.screen.x * 2.0 - 1.0, 1.0 - px.y / g.screen.y * 2.0, 0.0, 1.0);
    out.uv = mix(uv.xy, uv.zw, c * 0.5 + vec2<f32>(0.5));
    out.color = vec4<f32>(color.rgb * color.a, color.a);
    out.layer = layer;
    out.flags = flags;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var c = textureSample(tex, samp, in.uv, in.layer) * in.color;
    if (in.flags & 1u) != 0u {
        c.a = 0.0;
    }
    return c;
}
