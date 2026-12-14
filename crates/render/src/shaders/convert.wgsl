// Pack the rendered frame into a tightly packed buffer for readback: RGBA
// (4 bytes/px) or planar YUV 4:2:0, BT.709 limited range (1.5 bytes/px).
// One invocation writes one u32 word of the output, any frame size.

struct Params {
    width: u32,
    height: u32,
    words: u32,
    _pad: u32,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> out_words: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;

fn word_index(gid: vec3<u32>, nwg: vec3<u32>) -> u32 {
    return gid.y * nwg.x * 256u + gid.x;
}

fn rgb(x: u32, y: u32) -> vec3<f32> {
    return textureLoad(src, vec2<i32>(i32(x), i32(y)), 0).rgb;
}

const KR: f32 = 0.2126;
const KG: f32 = 0.7152;
const KB: f32 = 0.0722;

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(KR, KG, KB));
}

fn to_byte(v: f32) -> u32 {
    return u32(clamp(round(v), 0.0, 255.0));
}

fn yuv_byte(i: u32) -> u32 {
    let w = p.width;
    let h = p.height;
    let npx = w * h;
    if i < npx {
        return to_byte(16.0 + 219.0 * luma(rgb(i % w, i / w)));
    }
    let cw = w / 2u;
    let nc = cw * (h / 2u);
    var j = i - npx;
    var is_v = false;
    if j >= nc {
        j = j - nc;
        is_v = true;
    }
    if j >= nc {
        return 0u;
    }
    let x = (j % cw) * 2u;
    let y = (j / cw) * 2u;
    let c = (rgb(x, y) + rgb(x + 1u, y) + rgb(x, y + 1u) + rgb(x + 1u, y + 1u)) * 0.25;
    let l = luma(c);
    if is_v {
        return to_byte(128.0 + 224.0 * (c.r - l) / 1.5748);
    }
    return to_byte(128.0 + 224.0 * (c.b - l) / 1.8556);
}

@compute @workgroup_size(256)
fn yuv_main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let word = word_index(gid, nwg);
    if word >= p.words {
        return;
    }
    let b = word * 4u;
    out_words[word] = yuv_byte(b) | (yuv_byte(b + 1u) << 8u) | (yuv_byte(b + 2u) << 16u) | (yuv_byte(b + 3u) << 24u);
}

@compute @workgroup_size(256)
fn rgba_main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let i = word_index(gid, nwg);
    if i >= p.width * p.height {
        return;
    }
    let c = rgb(i % p.width, i / p.width);
    out_words[i] = pack4x8unorm(vec4<f32>(c, 1.0));
}
