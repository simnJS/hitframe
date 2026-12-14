// Slider bodies. Each segment instance draws a "tent" (two quads, depth 0 on
// the centre line rising to 1 at the edge) plus a cone at its start point, so
// the depth buffer ends up holding the distance to the slider path. A
// depth-only prepass keeps the minimum, then the colour pass (depth EQUAL,
// stencil write-once) shades each sample exactly once from that distance:
// overlapping parts never blend twice, and MSAA smooths the outer edge.

struct Globals {
    screen: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;

const CONE_SEGMENTS: u32 = 48u;
const TAU: f32 = 6.28318530718;

struct Segment {
    @location(0) p0: vec2<f32>,
    @location(1) p1: vec2<f32>,
    @location(2) misc: vec4<f32>,
    @location(3) border: vec4<f32>,
    @location(4) outer: vec4<f32>,
    @location(5) inner: vec4<f32>,
};

struct VOut {
    @builtin(position) @invariant pos: vec4<f32>,
    @location(0) dist: f32,
    @location(1) @interpolate(flat) alpha: f32,
    @location(2) @interpolate(flat) border: vec3<f32>,
    @location(3) @interpolate(flat) outer: vec4<f32>,
    @location(4) @interpolate(flat) inner: vec3<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, s: Segment) -> VOut {
    let r = s.misc.x;
    let dir = s.p1 - s.p0;
    let len = length(dir);
    var t = vec2<f32>(1.0, 0.0);
    if len > 1e-4 {
        t = dir / len;
    }
    let n = vec2<f32>(-t.y, t.x);
    var p: vec2<f32>;
    var d: f32;
    if vi < 12u {
        var quad = array<vec2<f32>, 6>(
            vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
            vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
        );
        let a = quad[vi % 6u];
        var side = 1.0;
        if vi >= 6u {
            side = -1.0;
        }
        p = mix(s.p0, s.p1, a.x) + n * (side * r * a.y);
        d = a.y;
    } else {
        let k = vi - 12u;
        let tri = k / 3u;
        let corner = k % 3u;
        if corner == 0u {
            p = s.p0;
            d = 0.0;
        } else {
            let ang = f32(tri + corner - 1u) * TAU / f32(CONE_SEGMENTS);
            p = s.p0 + vec2<f32>(cos(ang), sin(ang)) * r;
            d = 1.0;
        }
    }
    var out: VOut;
    let z = s.misc.y + d * s.misc.z;
    out.pos = vec4<f32>(p.x / g.screen.x * 2.0 - 1.0, 1.0 - p.y / g.screen.y * 2.0, z, 1.0);
    out.dist = d;
    out.alpha = s.misc.w;
    out.border = s.border.rgb;
    out.outer = s.outer;
    out.inner = s.inner.rgb;
    return out;
}

@fragment
fn fs_depth(v: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

// osu!stable's legacy slider gradient: position 0 at the edge, 1 on the path.
const SHADOW_PORTION: f32 = 0.078125; // 1 - 59/64
const BORDER_PORTION: f32 = 0.1875;

@fragment
fn fs_color(v: VOut) -> @location(0) vec4<f32> {
    let pos = 1.0 - clamp(v.dist, 0.0, 1.0);
    let w = max(fwidth(pos), 1e-4) * 0.75;
    let shadow = vec4<f32>(0.0, 0.0, 0.0, 0.25 * pos / SHADOW_PORTION);
    let border = vec4<f32>(v.border, 1.0);
    let f = clamp((pos - BORDER_PORTION) / (1.0 - BORDER_PORTION), 0.0, 1.0);
    let ta = v.outer.a;
    let track = vec4<f32>(mix(v.outer.rgb, v.inner, f) * ta, ta);
    var c = mix(shadow, border, smoothstep(SHADOW_PORTION - w, SHADOW_PORTION + w, pos));
    c = mix(c, track, smoothstep(BORDER_PORTION - w, BORDER_PORTION + w, pos));
    return c * v.alpha;
}

// Full-screen triangle resetting depth to 1 and stencil to 0.
@vertex
fn vs_reset(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 1.0, 1.0);
}

@fragment
fn fs_reset() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}
