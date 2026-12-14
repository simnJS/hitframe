// Instanced sprites: textured quads from the atlas, rounded rectangles, pies,
// soft glows and the flashlight mask. Output is premultiplied alpha; additive sprites
// write alpha 0 so the same blend state (One, OneMinusSrcAlpha) adds them.

struct Globals {
    screen: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var atlas: texture_2d_array<f32>;
@group(0) @binding(2) var samp: sampler;

struct Instance {
    @location(0) center: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    @location(2) uv: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) params: vec4<f32>,
    @location(5) rotation: f32,
    @location(6) layer: u32,
    @location(7) kind: u32,
    @location(8) flags: u32,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) local: vec2<f32>,
    @location(3) @interpolate(flat) layer: u32,
    @location(4) @interpolate(flat) kind: u32,
    @location(5) @interpolate(flat) flags: u32,
    @location(6) @interpolate(flat) params: vec4<f32>,
    @location(7) @interpolate(flat) half_size: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, i: Instance) -> VOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[vi];
    let local = c * i.half_size;
    let cs = cos(i.rotation);
    let sn = sin(i.rotation);
    let p = i.center + vec2<f32>(local.x * cs - local.y * sn, local.x * sn + local.y * cs);
    var out: VOut;
    out.pos = vec4<f32>(p.x / g.screen.x * 2.0 - 1.0, 1.0 - p.y / g.screen.y * 2.0, 0.0, 1.0);
    out.uv = mix(i.uv.xy, i.uv.zw, c * 0.5 + 0.5);
    out.color = i.color;
    out.local = abs(c * i.half_size) * sign(c);
    out.layer = i.layer;
    out.kind = i.kind;
    out.flags = i.flags;
    out.params = i.params;
    out.half_size = abs(i.half_size);
    return out;
}

fn rounded_rect_cover(p: vec2<f32>, half_size: vec2<f32>, r: f32) -> f32 {
    let rr = min(r, min(half_size.x, half_size.y));
    let q = abs(p) - half_size + vec2<f32>(rr);
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rr;
    return clamp(0.5 - d, 0.0, 1.0);
}

@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    // Sample in uniform control flow (derivatives for mip selection).
    let t = textureSample(atlas, samp, v.uv, v.layer);
    var c: vec4<f32>;
    switch v.kind {
        case 1u: {
            let cover = rounded_rect_cover(v.local, v.half_size, v.params.x);
            let a = v.color.a * cover;
            c = vec4<f32>(v.color.rgb * a, a);
        }
        case 2u: {
            let r = v.params.z;
            let d = length(v.local);
            var cover = clamp(r - d + 0.5, 0.0, 1.0);
            if v.params.y > 0.0 {
                cover = cover * clamp(d - v.params.y + 0.5, 0.0, 1.0);
            }
            if v.params.x < 1.0 {
                // Angle clockwise from 12 o'clock, 0..2pi.
                var ang = atan2(v.local.x, -v.local.y);
                if ang < 0.0 {
                    ang = ang + 6.28318530718;
                }
                let end = v.params.x * 6.28318530718;
                let arc = min(end - ang, ang) * max(d, 1.0);
                cover = cover * clamp(arc + 0.5, 0.0, 1.0);
            }
            let a = v.color.a * cover;
            c = vec4<f32>(v.color.rgb * a, a);
        }
        case 3u: {
            let d = distance(v.pos.xy, v.params.xy);
            let a = v.color.a * smoothstep(v.params.z - v.params.w, v.params.z, d);
            c = vec4<f32>(v.color.rgb * a, a);
        }
        case 4u: {
            let d = clamp(length(v.local / v.half_size), 0.0, 1.0);
            let a = v.color.a * (1.0 - d) * (1.0 - d);
            c = vec4<f32>(v.color.rgb * a, a);
        }
        default: {
            c = vec4<f32>(t.rgb * v.color.rgb * v.color.a, t.a * v.color.a);
        }
    }
    if (v.flags & 1u) != 0u {
        c.a = 0.0;
    }
    return c;
}
