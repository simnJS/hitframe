// Copy the finished frame (resolved frame or motion blur accumulation) into
// the caller's view: a browser canvas, a window, a texture. Texel values are
// the frame's 8-bit colours in gamma space (osu! blends that way), so:
// - non-sRGB targets (Bgra8Unorm, Rgba8Unorm, the browser canvas formats)
//   get them as they are: bytes identical to the video's RGBA frames;
// - sRGB targets encode what the shader writes, so `fs_srgb` decodes first
//   and the stored bytes are again the frame's.
// A view of another size gets the nearest texel (stretched), exact at the
// same size. Output is opaque.

struct Params {
    // Frame texels per target pixel.
    scale: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<uniform> p: Params;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn frame_rgb(pos: vec2<f32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(src));
    let texel = clamp(vec2<i32>(floor(pos * p.scale)), vec2<i32>(0), size - vec2<i32>(1));
    return textureLoad(src, texel, 0).rgb;
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(frame_rgb(pos.xy), 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

@fragment
fn fs_srgb(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(srgb_to_linear(frame_rgb(pos.xy)), 1.0);
}
