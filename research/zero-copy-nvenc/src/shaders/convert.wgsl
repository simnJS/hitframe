// Pack the rendered RGBA frame into YUV 4:2:0, BT.709 limited range, with the
// same arithmetic as crates/render's convert pass (chroma = 2x2 average).
//   nv12_main: NVENC input. Y plane then interleaved UV plane, `pitch` bytes
//              per row, UV plane at byte `chroma_offset`. One invocation per
//              4x2 pixel block (width multiple of 4).
//   i420_main: ffmpeg `yuv420p`. Y, U, V planes, no padding. One invocation
//              per 8x2 pixel block (width multiple of 8).

struct Params {
    width: u32,
    height: u32,
    pitch: u32,
    chroma_offset: u32,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> out_words: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;

fn rgb(x: u32, y: u32) -> vec3<f32> {
    return textureLoad(src, vec2<i32>(i32(x), i32(y)), 0).rgb;
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn to_byte(v: f32) -> u32 {
    return u32(clamp(round(v), 0.0, 255.0));
}

fn y_byte(c: vec3<f32>) -> u32 {
    return to_byte(16.0 + 219.0 * luma(c));
}

fn u_byte(c: vec3<f32>) -> u32 {
    return to_byte(128.0 + 224.0 * (c.b - luma(c)) / 1.8556);
}

fn v_byte(c: vec3<f32>) -> u32 {
    return to_byte(128.0 + 224.0 * (c.r - luma(c)) / 1.5748);
}

// Same summation order as the renderer so both paths get identical bytes.
fn chroma(x: u32, y: u32) -> vec3<f32> {
    return (rgb(x, y) + rgb(x + 1u, y) + rgb(x, y + 1u) + rgb(x + 1u, y + 1u)) * 0.25;
}

@compute @workgroup_size(16, 8)
fn nv12_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x0 = gid.x * 4u;
    let y0 = gid.y * 2u;
    if x0 >= p.width || y0 >= p.height {
        return;
    }
    var row0 = 0u;
    var row1 = 0u;
    for (var i = 0u; i < 4u; i++) {
        row0 |= y_byte(rgb(x0 + i, y0)) << (8u * i);
        row1 |= y_byte(rgb(x0 + i, y0 + 1u)) << (8u * i);
    }
    let c0 = chroma(x0, y0);
    let c1 = chroma(x0 + 2u, y0);
    out_words[(y0 * p.pitch + x0) / 4u] = row0;
    out_words[((y0 + 1u) * p.pitch + x0) / 4u] = row1;
    out_words[(p.chroma_offset + gid.y * p.pitch + x0) / 4u] =
        u_byte(c0) | (v_byte(c0) << 8u) | (u_byte(c1) << 16u) | (v_byte(c1) << 24u);
}

@compute @workgroup_size(16, 8)
fn i420_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x0 = gid.x * 8u;
    let y0 = gid.y * 2u;
    if x0 >= p.width || y0 >= p.height {
        return;
    }
    let w = p.width;
    let cw = w / 2u;
    let y_words = (w * p.height) / 4u;
    let c_words = (cw * (p.height / 2u)) / 4u;
    var u = 0u;
    var v = 0u;
    for (var half = 0u; half < 2u; half++) {
        var row0 = 0u;
        var row1 = 0u;
        for (var i = 0u; i < 4u; i++) {
            let x = x0 + half * 4u + i;
            row0 |= y_byte(rgb(x, y0)) << (8u * i);
            row1 |= y_byte(rgb(x, y0 + 1u)) << (8u * i);
        }
        out_words[(y0 * w + x0) / 4u + half] = row0;
        out_words[((y0 + 1u) * w + x0) / 4u + half] = row1;
        for (var j = 0u; j < 2u; j++) {
            let x = x0 + half * 4u + j * 2u;
            let c = chroma(x, y0);
            let shift = 8u * (half * 2u + j);
            u |= u_byte(c) << shift;
            v |= v_byte(c) << shift;
        }
    }
    let ci = (gid.y * cw + x0 / 2u) / 4u;
    out_words[y_words + ci] = u;
    out_words[y_words + c_words + ci] = v;
}
