//! Synthetic, deterministic "osu!-like" frame: a dimmed background, hit
//! circles with approach circles and numbers, sliders drawn as chains of
//! circles, follow points, a cursor with an additive trail, judgement bursts
//! and a HUD (score, combo, accuracy, bars, key overlay, hit error meter).
//! Several hundred textured sprites per frame, all moving.

use bytemuck::{Pod, Zeroable};

/// One instanced quad.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Sprite {
    /// Centre, screen px.
    pub center: [f32; 2],
    /// Half size, screen px.
    pub half: [f32; 2],
    pub uv: [f32; 4],
    /// Straight-alpha tint.
    pub color: [f32; 4],
    /// Clockwise, radians.
    pub rotation: f32,
    pub layer: u32,
    /// `FLAG_ADDITIVE`.
    pub flags: u32,
    pub _pad: u32,
}

pub const FLAG_ADDITIVE: u32 = 1;

/// Atlas layers.
pub const L_CIRCLE: u32 = 0;
pub const L_OVERLAY: u32 = 1;
pub const L_APPROACH: u32 = 2;
pub const L_CURSOR: u32 = 3;
pub const L_TRAIL: u32 = 4;
pub const L_DOT: u32 = 5;
pub const L_RECT: u32 = 6;
pub const L_SLIDER: u32 = 7;
pub const L_DIGIT0: u32 = 8;
pub const L_STAR: u32 = 18;
pub const L_BURST: u32 = 19;
pub const LAYERS: u32 = 20;
pub const ATLAS_SIZE: u32 = 256;

const COMBO_COLOURS: [[f32; 3]; 4] = [
    [1.0, 0.45, 0.55],
    [0.45, 0.75, 1.0],
    [0.55, 1.0, 0.55],
    [1.0, 0.85, 0.4],
];

/// Seconds between two hit objects.
const SPACING: f64 = 0.21;
/// Approach time (AR 9).
const PREEMPT: f64 = 0.6;
const FADE_OUT: f64 = 0.25;
const SLIDER_TIME: f64 = 0.45;

fn hash(k: i64, salt: u64) -> f32 {
    let mut x =
        (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 31;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 29;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

/// Hit object `k`: time, playfield position (osu px), slider end if any.
fn object(k: i64) -> (f64, [f32; 2], Option<[f32; 2]>) {
    let t = k as f64 * SPACING;
    let p = [32.0 + hash(k, 1) * 448.0, 32.0 + hash(k, 2) * 320.0];
    let slider = (k.rem_euclid(3) == 0).then(|| {
        let a = hash(k, 3) * std::f32::consts::TAU;
        [
            (p[0] + a.cos() * 170.0).clamp(16.0, 496.0),
            (p[1] + a.sin() * 170.0).clamp(16.0, 368.0),
        ]
    });
    (t, p, slider)
}

fn lerp2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Cursor position (osu px) at time `t`: moves from object to object.
fn cursor(t: f64) -> [f32; 2] {
    let k = (t / SPACING).floor() as i64;
    let (tk, pk, sk) = object(k);
    let (tn, pn, _) = object(k + 1);
    let start = match sk {
        Some(end) => {
            let f = ((t - tk) / SLIDER_TIME).clamp(0.0, 1.0) as f32;
            if t - tk < SLIDER_TIME {
                return lerp2(pk, end, f);
            }
            end
        }
        None => pk,
    };
    let from = if sk.is_some() { tk + SLIDER_TIME } else { tk };
    let f = ((t - from) / (tn - from)).clamp(0.0, 1.0) as f32;
    let f = f * f * (3.0 - 2.0 * f);
    lerp2(start, pn, f)
}

pub struct Frame {
    pub background: Sprite,
    pub sprites: Vec<Sprite>,
}

/// Build the sprites of the frame at `t` seconds for a `width` x `height` screen.
pub fn build(t: f64, width: u32, height: u32, out: &mut Frame) {
    let (w, h) = (width as f32, height as f32);
    let scale = h / 480.0; // osu px -> screen px (playfield is 384 of 480 rows)
    let ox = (w - 512.0 * scale) / 2.0;
    let oy = (h - 384.0 * scale) / 2.0 + 8.0 * scale;
    let to_screen = |p: [f32; 2]| [ox + p[0] * scale, oy + p[1] * scale];
    let sprites = &mut out.sprites;
    sprites.clear();

    let quad = |center: [f32; 2], size: f32, layer: u32, color: [f32; 4]| Sprite {
        center,
        half: [size / 2.0, size / 2.0],
        uv: [0.0, 0.0, 1.0, 1.0],
        color,
        rotation: 0.0,
        layer,
        flags: 0,
        _pad: 0,
    };

    // Background: slow Ken Burns pan, dimmed to 20 %.
    let zoom = 1.06 + 0.04 * (t * 0.1).sin() as f32;
    out.background = Sprite {
        center: [w / 2.0 + (t * 0.3).sin() as f32 * w * 0.02, h / 2.0],
        half: [w / 2.0 * zoom, h / 2.0 * zoom],
        uv: [0.0, 0.0, 1.0, 1.0],
        color: [0.2, 0.2, 0.2, 1.0],
        rotation: 0.0,
        layer: 0,
        flags: 0,
        _pad: 0,
    };

    let radius = 36.5 * scale; // CS 4
    let diameter = radius * 2.0 / 0.9;

    // Follow points between consecutive objects about to be hit.
    let k_now = (t / SPACING).floor() as i64;
    for k in k_now - 1..=k_now + 3 {
        let (tk, pk, sk) = object(k);
        let (tn, pn, _) = object(k + 1);
        if tn - t > PREEMPT || t > tn {
            continue;
        }
        let from = sk.unwrap_or(pk);
        let a = (((tn - t) / PREEMPT) as f32).clamp(0.0, 1.0);
        let _ = tk;
        for i in 1..8 {
            let p = lerp2(from, pn, i as f32 / 8.0);
            sprites.push(quad(
                to_screen(p),
                10.0 * scale,
                L_DOT,
                [1.0, 1.0, 1.0, 0.6 * (1.0 - a * 0.5)],
            ));
        }
    }

    // Hit objects, later ones first so earlier ones are drawn on top.
    let k_first = ((t - FADE_OUT - SLIDER_TIME) / SPACING).floor() as i64;
    let k_last = ((t + PREEMPT) / SPACING).ceil() as i64;
    for k in (k_first..=k_last).rev() {
        let (tk, p, slider) = object(k);
        let end_time = tk + if slider.is_some() { SLIDER_TIME } else { 0.0 };
        if tk - t > PREEMPT || t - end_time > FADE_OUT {
            continue;
        }
        let colour = COMBO_COLOURS[(k.div_euclid(6)).rem_euclid(4) as usize];
        let fade_in = (((t - (tk - PREEMPT)) / (PREEMPT * 0.6)) as f32).clamp(0.0, 1.0);
        let (alpha, grow) = if t > end_time {
            let f = ((t - end_time) / FADE_OUT) as f32;
            (1.0 - f, 1.0 + 0.4 * f)
        } else {
            (fade_in, 1.0)
        };

        if let Some(end) = slider {
            // Body: a chain of overlapping circles (real renderer: a mesh).
            let n = 48;
            for i in (0..=n).rev() {
                let q = lerp2(p, end, i as f32 / n as f32);
                sprites.push(quad(
                    to_screen(q),
                    diameter,
                    L_SLIDER,
                    [
                        colour[0] * 0.5,
                        colour[1] * 0.5,
                        colour[2] * 0.5,
                        alpha * 0.9,
                    ],
                ));
            }
            // Reverse arrow-ish end circle.
            sprites.push(quad(
                to_screen(end),
                diameter,
                L_OVERLAY,
                [1.0, 1.0, 1.0, alpha],
            ));
            // Slider ball and follow circle.
            if t >= tk && t <= end_time {
                let f = ((t - tk) / SLIDER_TIME) as f32;
                let q = to_screen(lerp2(p, end, f));
                sprites.push(quad(
                    q,
                    diameter,
                    L_CIRCLE,
                    [colour[0], colour[1], colour[2], 1.0],
                ));
                sprites.push(quad(q, diameter * 2.2, L_APPROACH, [1.0, 1.0, 1.0, 0.9]));
            }
        }

        // Head circle (fades out at the head time for sliders).
        let head_alpha = if slider.is_some() && t > tk {
            1.0 - (((t - tk) / FADE_OUT) as f32).clamp(0.0, 1.0)
        } else {
            alpha
        };
        let head_grow = if slider.is_some() && t > tk {
            1.0 + 0.4 * (((t - tk) / FADE_OUT) as f32).clamp(0.0, 1.0)
        } else {
            grow
        };
        if head_alpha > 0.0 {
            let c = to_screen(p);
            sprites.push(quad(
                c,
                diameter * head_grow,
                L_CIRCLE,
                [colour[0], colour[1], colour[2], head_alpha],
            ));
            sprites.push(quad(
                c,
                diameter * head_grow,
                L_OVERLAY,
                [1.0, 1.0, 1.0, head_alpha],
            ));
            let digit = L_DIGIT0 + 1 + (k.rem_euclid(6)) as u32;
            sprites.push(quad(c, diameter * 0.45, digit, [1.0, 1.0, 1.0, head_alpha]));
        }
        // Approach circle.
        if t < tk {
            let f = ((tk - t) / PREEMPT) as f32;
            sprites.push(quad(
                to_screen(p),
                diameter * (1.0 + 3.0 * f),
                L_APPROACH,
                [colour[0], colour[1], colour[2], fade_in],
            ));
        }
        // Judgement burst and particles after the hit.
        let since = t - end_time;
        if (0.0..0.6).contains(&since) {
            let f = (since / 0.6) as f32;
            let c = to_screen(slider.unwrap_or(p));
            sprites.push(quad(
                c,
                diameter * (1.0 + f),
                L_BURST,
                [1.0, 0.9, 0.5, 1.0 - f],
            ));
            for j in 0..8 {
                let a = j as f32 / 8.0 * std::f32::consts::TAU + hash(k, 9);
                let d = radius * (0.5 + 2.5 * f);
                let mut s = quad(
                    [c[0] + a.cos() * d, c[1] + a.sin() * d],
                    radius * 0.5,
                    L_STAR,
                    [1.0, 1.0, 0.8, 1.0 - f],
                );
                s.rotation = a + f * 3.0;
                s.flags = FLAG_ADDITIVE;
                sprites.push(s);
            }
        }
    }

    // Cursor trail (additive) and cursor.
    for i in (1..=48).rev() {
        let p = to_screen(cursor(t - i as f64 * 0.0035));
        let mut s = quad(
            p,
            28.0 * scale,
            L_TRAIL,
            [1.0, 0.95, 0.7, 0.8 * (1.0 - i as f32 / 49.0)],
        );
        s.flags = FLAG_ADDITIVE;
        sprites.push(s);
    }
    let mut c = quad(
        to_screen(cursor(t)),
        40.0 * scale,
        L_CURSOR,
        [1.0, 1.0, 1.0, 1.0],
    );
    c.rotation = t as f32 * 2.0;
    sprites.push(c);

    // HUD.
    let digit_w = 18.0 * scale;
    let mut number =
        |value: u64, digits: usize, right: f32, y: f32, size: f32, colour: [f32; 4]| {
            let mut v = value;
            for i in 0..digits {
                let d = (v % 10) as u32;
                v /= 10;
                sprites.push(quad(
                    [right - (i as f32 + 0.5) * size * 0.7, y],
                    size,
                    L_DIGIT0 + d,
                    colour,
                ));
            }
        };
    let hits = (t / SPACING).max(0.0) as u64;
    let white = [1.0, 1.0, 1.0, 1.0];
    number(
        hits * 3_141 + (t * 997.0) as u64,
        8,
        w - 10.0 * scale,
        22.0 * scale,
        digit_w * 1.6,
        white,
    );
    number(
        9_950 - (t as u64 % 300),
        4,
        w - 10.0 * scale,
        50.0 * scale,
        digit_w,
        white,
    );
    number(
        hits % 1000,
        4,
        140.0 * scale,
        h - 22.0 * scale,
        digit_w * 1.8,
        white,
    );
    number(
        400 + (t * 7.0) as u64 % 300,
        3,
        w - 10.0 * scale,
        h / 2.0,
        digit_w,
        white,
    );
    for (i, value) in [hits, hits / 17, hits / 41].into_iter().enumerate() {
        number(
            value,
            4,
            w - 10.0 * scale,
            h / 2.0 + (i as f32 + 1.0) * 24.0 * scale,
            digit_w * 0.9,
            white,
        );
    }
    let rect = |min: [f32; 2], max: [f32; 2], colour: [f32; 4]| Sprite {
        center: [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0],
        half: [(max[0] - min[0]) / 2.0, (max[1] - min[1]) / 2.0],
        uv: [0.25, 0.25, 0.75, 0.75],
        color: colour,
        rotation: 0.0,
        layer: L_RECT,
        flags: 0,
        _pad: 0,
    };
    // HP bar, progress bar.
    let hp = 0.6 + 0.3 * (t * 0.7).sin() as f32;
    sprites.push(rect(
        [10.0 * scale, 10.0 * scale],
        [w * 0.4, 22.0 * scale],
        [0.1, 0.1, 0.1, 0.7],
    ));
    sprites.push(rect(
        [10.0 * scale, 10.0 * scale],
        [10.0 * scale + (w * 0.4 - 10.0 * scale) * hp, 22.0 * scale],
        [0.6, 1.0, 0.4, 1.0],
    ));
    sprites.push(rect(
        [0.0, h - 4.0 * scale],
        [w * ((t / 120.0) as f32).fract(), h],
        [1.0, 1.0, 1.0, 0.6],
    ));
    // Key overlay.
    for i in 0..4u32 {
        let pressed = ((t * 4.7 + i as f64 * 0.3).sin() > 0.3) as u32 as f32;
        let y = h / 2.0 - 60.0 * scale + i as f32 * 32.0 * scale;
        sprites.push(rect(
            [w - 40.0 * scale, y],
            [w - 12.0 * scale, y + 28.0 * scale],
            [1.0, 0.8 * pressed + 0.2, 0.3, 0.8],
        ));
    }
    // Hit error meter: centre bar and the last 40 hits.
    sprites.push(rect(
        [w / 2.0 - 100.0 * scale, h - 30.0 * scale],
        [w / 2.0 + 100.0 * scale, h - 26.0 * scale],
        [0.2, 0.6, 1.0, 0.8],
    ));
    for i in 0..40i64 {
        let k = k_now - i;
        let off = (hash(k, 7) - 0.5) * 180.0 * scale;
        sprites.push(rect(
            [w / 2.0 + off - 1.5 * scale, h - 40.0 * scale],
            [w / 2.0 + off + 1.5 * scale, h - 16.0 * scale],
            [1.0, 1.0, 1.0, 1.0 - i as f32 / 40.0],
        ));
    }
}

// ---------------------------------------------------------------------------
// Procedural textures (premultiplied RGBA8).

fn smooth(edge: f32, d: f32, aa: f32) -> f32 {
    (0.5 - (d - edge) / aa).clamp(0.0, 1.0)
}

fn shade(layer: u32, x: f32, y: f32) -> [f32; 4] {
    // x, y in -1..1
    let r = (x * x + y * y).sqrt();
    let aa = 2.0 / ATLAS_SIZE as f32;
    let ring = |inner: f32, outer: f32| smooth(outer, r, aa) * (1.0 - smooth(inner, r, aa));
    match layer {
        L_CIRCLE => {
            let a = smooth(0.9, r, aa);
            let g = 0.75 + 0.25 * (1.0 - r);
            [g, g, g, a]
        }
        L_OVERLAY => {
            let a = ring(0.8, 0.92).max(0.25 * ring(0.6, 0.8));
            [1.0, 1.0, 1.0, a]
        }
        L_APPROACH => [1.0, 1.0, 1.0, ring(0.9, 0.97)],
        L_CURSOR => {
            let core = smooth(0.45, r, aa);
            let glow = (1.0 - r).clamp(0.0, 1.0).powi(2);
            let a = core.max(glow * 0.8);
            [1.0, 0.9 + 0.1 * core, 0.5 + 0.5 * core, a]
        }
        L_TRAIL => {
            let a = (-r * r * 6.0).exp() * smooth(1.0, r, aa);
            [1.0, 1.0, 1.0, a]
        }
        L_DOT => [1.0, 1.0, 1.0, smooth(0.35, r, aa)],
        L_RECT => [1.0, 1.0, 1.0, 1.0],
        L_SLIDER => {
            let border = ring(0.8, 0.92);
            let inner = smooth(0.8, r, aa);
            let g = 0.5 + 0.5 * r;
            let a = border.max(inner * 0.85);
            let c = border + (1.0 - border) * g;
            [c, c, c, a]
        }
        l if (L_DIGIT0..L_DIGIT0 + 10).contains(&l) => {
            [1.0, 1.0, 1.0, digit(l - L_DIGIT0, x, y, aa)]
        }
        L_STAR => {
            let a = (1.0 - (x.abs() * y.abs()).sqrt() * 4.0 - r * 0.6).clamp(0.0, 1.0);
            [1.0, 1.0, 1.0, a]
        }
        L_BURST => {
            let a = ring(0.55, 0.75) * 0.8 + ring(0.3, 0.4) * 0.6;
            [1.0, 1.0, 1.0, a.min(1.0)]
        }
        _ => [0.0; 4],
    }
}

/// Seven-segment digit.
fn digit(d: u32, x: f32, y: f32, aa: f32) -> f32 {
    const SEGS: [u8; 10] = [
        0b0111111, 0b0000110, 0b1011011, 0b1001111, 0b1100110, 0b1101101, 0b1111101, 0b0000111,
        0b1111111, 0b1101111,
    ];
    // a b c d e f g: top, top-right, bottom-right, bottom, bottom-left, top-left, middle.
    let segs = [
        ((0.0, -0.8), (0.45, 0.08)),
        ((0.5, -0.4), (0.08, 0.38)),
        ((0.5, 0.4), (0.08, 0.38)),
        ((0.0, 0.8), (0.45, 0.08)),
        ((-0.5, 0.4), (0.08, 0.38)),
        ((-0.5, -0.4), (0.08, 0.38)),
        ((0.0, 0.0), (0.45, 0.08)),
    ];
    let mut a: f32 = 0.0;
    for (i, ((cx, cy), (hx, hy))) in segs.iter().enumerate() {
        if SEGS[d as usize] & (1 << i) == 0 {
            continue;
        }
        let dx = (x - cx).abs() - hx;
        let dy = (y - cy).abs() - hy;
        let dist = dx.max(dy).min(0.0) + (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() - 0.03;
        a = a.max(smooth(0.0, dist, aa));
    }
    a
}

/// `levels[mip]` = all layers of that mip, layer after layer.
pub fn atlas() -> Vec<Vec<u8>> {
    let size = ATLAS_SIZE as usize;
    let mut base = vec![0u8; size * size * 4 * LAYERS as usize];
    for layer in 0..LAYERS {
        for py in 0..size {
            for px in 0..size {
                let x = (px as f32 + 0.5) / size as f32 * 2.0 - 1.0;
                let y = (py as f32 + 0.5) / size as f32 * 2.0 - 1.0;
                let [r, g, b, a] = shade(layer, x, y);
                let i = ((layer as usize * size + py) * size + px) * 4;
                base[i] = (r * a * 255.0).round() as u8;
                base[i + 1] = (g * a * 255.0).round() as u8;
                base[i + 2] = (b * a * 255.0).round() as u8;
                base[i + 3] = (a * 255.0).round() as u8;
            }
        }
    }
    let mut levels = vec![base];
    let mut s = size;
    while s > 1 {
        let prev = levels.last().unwrap();
        let n = s / 2;
        let mut next = vec![0u8; n * n * 4 * LAYERS as usize];
        for layer in 0..LAYERS as usize {
            for y in 0..n {
                for x in 0..n {
                    for c in 0..4 {
                        let at =
                            |xx: usize, yy: usize| prev[((layer * s + yy) * s + xx) * 4 + c] as u32;
                        let sum = at(2 * x, 2 * y)
                            + at(2 * x + 1, 2 * y)
                            + at(2 * x, 2 * y + 1)
                            + at(2 * x + 1, 2 * y + 1);
                        next[((layer * n + y) * n + x) * 4 + c] = sum.div_ceil(4) as u8;
                    }
                }
            }
        }
        levels.push(next);
        s = n;
    }
    levels
}

/// 1920x1080 opaque "photo": soft gradients, blobs and grain.
pub fn background() -> (u32, u32, Vec<u8>) {
    let (w, h) = (1920usize, 1080usize);
    let mut px = vec![0u8; w * h * 4];
    let blobs: Vec<([f32; 2], f32, [f32; 3])> = (0..24)
        .map(|i| {
            (
                [hash(i, 11) * w as f32, hash(i, 12) * h as f32],
                80.0 + hash(i, 13) * 400.0,
                [hash(i, 14), hash(i, 15), hash(i, 16)],
            )
        })
        .collect();
    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            let mut c = [0.2 + 0.5 * fx, 0.25 + 0.3 * fy, 0.6 - 0.3 * fx * fy];
            for (p, r, col) in &blobs {
                let d = ((x as f32 - p[0]).powi(2) + (y as f32 - p[1]).powi(2)).sqrt() / r;
                let f = (-d * d).exp() * 0.6;
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - f) + col[k] * f;
                }
            }
            let grain = (hash((y * w + x) as i64, 17) - 0.5) * 0.06;
            let i = (y * w + x) * 4;
            for k in 0..3 {
                px[i + k] = ((c[k] + grain).clamp(0.0, 1.0) * 255.0) as u8;
            }
            px[i + 3] = 255;
        }
    }
    (w as u32, h as u32, px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_have_hundreds_of_sprites() {
        let mut frame = Frame {
            background: Zeroable::zeroed(),
            sprites: Vec::new(),
        };
        let (mut total, mut min, mut max) = (0, usize::MAX, 0);
        for i in 0..3600 {
            build(10.0 + i as f64 / 60.0, 1920, 1080, &mut frame);
            let n = frame.sprites.len() + 1;
            total += n;
            min = min.min(n);
            max = max.max(n);
        }
        let avg = total / 3600;
        println!("sprites per frame: avg {avg}, min {min}, max {max}");
        assert!(avg > 200, "{avg}");
    }

    #[test]
    fn atlas_has_every_mip() {
        let levels = atlas();
        assert_eq!(levels.len(), ATLAS_SIZE.trailing_zeros() as usize + 1);
        assert_eq!(
            levels[0].len(),
            (ATLAS_SIZE * ATLAS_SIZE * 4 * LAYERS) as usize
        );
        assert_eq!(levels.last().unwrap().len(), (4 * LAYERS) as usize);
    }
}
