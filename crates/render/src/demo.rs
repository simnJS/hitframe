//! A synthetic play and skin, generated in code: for tests, benchmarks and
//! visual checks when no real replay / skin is at hand. The play is a short
//! map (circles, jumps, a stream, sliders with repeats and ticks, a spinner,
//! a break) "played" by a deterministic auto-cursor with a few misses and
//! off-centre hits; the skin draws simple versions of every element the
//! renderer uses.

use std::f32::consts::{PI, TAU};

use glam::Vec2;
use image::{Rgba, RgbaImage};
use osu_sim::{
    BeatmapInfo, Difficulty, EventKind, GameEvent, Grade, HitObject, Judgment, Keys, Mods,
    ObjectKind, ObjectResult, ReplayFrame, Ruleset, SampleSet, Samples, Simulation, SliderData,
    SliderResult, SliderTick, SpinnerResult, Stats,
};
use osu_skin::{Skin, Texture};

// ---------------------------------------------------------------- skin

fn canvas(w: u32, h: u32, f: impl Fn(Vec2) -> [f32; 4]) -> RgbaImage {
    // 2x2 supersampling, premultiplied average.
    let c = Vec2::new(w as f32, h as f32) / 2.0;
    RgbaImage::from_fn(w, h, |x, y| {
        let mut acc = [0.0f32; 4];
        for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let p = Vec2::new(x as f32 + dx, y as f32 + dy) - c;
            let s = f(p);
            let a = s[3].clamp(0.0, 1.0);
            acc[0] += s[0] * a;
            acc[1] += s[1] * a;
            acc[2] += s[2] * a;
            acc[3] += a;
        }
        let a = acc[3] / 4.0;
        if a <= 0.0 {
            return Rgba([0, 0, 0, 0]);
        }
        let px = |v: f32| ((v / 4.0 / a).clamp(0.0, 1.0) * 255.0).round() as u8;
        Rgba([
            px(acc[0]),
            px(acc[1]),
            px(acc[2]),
            (a * 255.0).round() as u8,
        ])
    })
}

fn over(top: [f32; 4], bottom: [f32; 4]) -> [f32; 4] {
    let a = top[3] + bottom[3] * (1.0 - top[3]);
    if a <= 0.0 {
        return [0.0; 4];
    }
    let mix = |i: usize| (top[i] * top[3] + bottom[i] * bottom[3] * (1.0 - top[3])) / a;
    [mix(0), mix(1), mix(2), a]
}

fn bold_font() -> fontdue::Font {
    fontdue::Font::from_bytes(osu_skin::fonts::BOLD, fontdue::FontSettings::default())
        .expect("Exo 2 Bold")
}

/// `text` filled with `fill`, outlined with `outline` (`ow` px), at least
/// `min_width` px wide (centred).
fn text_image(
    font: &fontdue::Font,
    text: &str,
    px: f32,
    fill: [f32; 3],
    outline: [f32; 4],
    ow: f32,
    min_width: u32,
) -> RgbaImage {
    let pad = ow.ceil() as i32 + 2;
    let lm = font.horizontal_line_metrics(px).unwrap();
    let glyphs: Vec<(fontdue::Metrics, Vec<u8>)> =
        text.chars().map(|c| font.rasterize(c, px)).collect();
    let advance: f32 = glyphs.iter().map(|(m, _)| m.advance_width).sum();
    let tw = (advance.ceil() as i32 + 2 * pad).max(min_width as i32);
    let th = ((lm.ascent - lm.descent) * 0.86).ceil() as i32 + 2 * pad;
    let mut cov = vec![0.0f32; (tw * th) as usize];
    let mut x = (tw as f32 - advance) / 2.0;
    let baseline = pad as f32 + lm.ascent * 0.86;
    for (m, bitmap) in &glyphs {
        let gx = (x + m.xmin as f32).round() as i32;
        let gy = (baseline - m.ymin as f32 - m.height as f32).round() as i32;
        for j in 0..m.height as i32 {
            for i in 0..m.width as i32 {
                let (px_, py_) = (gx + i, gy + j);
                if px_ >= 0 && py_ >= 0 && px_ < tw && py_ < th {
                    let v = bitmap[(j * m.width as i32 + i) as usize] as f32 / 255.0;
                    let c = &mut cov[(py_ * tw + px_) as usize];
                    *c = c.max(v);
                }
            }
        }
        x += m.advance_width;
    }
    let r = ow.ceil() as i32;
    RgbaImage::from_fn(tw as u32, th as u32, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let c = cov[(y * tw + x) as usize];
        let mut o = 0.0f32;
        if ow > 0.0 {
            for dy in -r..=r {
                for dx in -r..=r {
                    let d = ((dx * dx + dy * dy) as f32).sqrt();
                    if d <= ow + 0.5 {
                        let (sx, sy) = (x + dx, y + dy);
                        if sx >= 0 && sy >= 0 && sx < tw && sy < th {
                            let k = (ow + 0.5 - d).min(1.0);
                            o = o.max(cov[(sy * tw + sx) as usize] * k);
                        }
                    }
                }
            }
        }
        let p = over(
            [fill[0], fill[1], fill[2], c],
            [outline[0], outline[1], outline[2], o * outline[3]],
        );
        Rgba([
            (p[0] * 255.0) as u8,
            (p[1] * 255.0) as u8,
            (p[2] * 255.0) as u8,
            (p[3] * 255.0).round() as u8,
        ])
    })
}

fn ring(p: Vec2, r0: f32, r1: f32) -> bool {
    let d = p.length();
    d >= r0 && d <= r1
}

/// A skin drawn in code covering every element the renderer uses (@2x
/// textures for objects, @1x for large HUD / spinner parts).
pub fn skin() -> Skin {
    let mut s = Skin::empty();
    let mut put =
        |name: &str, img: RgbaImage, scale: f32| s.insert_texture(name, Texture::new(img, scale));
    let font = bold_font();

    // Hit circle: tinted disc with a soft centre highlight and a dark rim.
    put(
        "hitcircle",
        canvas(256, 256, |p| {
            let d = p.length();
            if d > 124.0 {
                [0.0; 4]
            } else if d > 118.0 {
                [0.0, 0.0, 0.0, 0.45 * (124.0 - d) / 6.0]
            } else {
                let g = 0.72 + 0.28 * (1.0 - d / 118.0).powf(0.6);
                [g, g, g, 1.0]
            }
        }),
        2.0,
    );
    put(
        "hitcircleoverlay",
        canvas(256, 256, |p| {
            let d = p.length();
            if ring(p, 103.0, 106.0) || ring(p, 116.0, 119.0) {
                [0.1, 0.1, 0.1, 0.7]
            } else if ring(p, 106.0, 116.0) {
                [1.0, 1.0, 1.0, 1.0]
            } else if d < 103.0 {
                [0.0, 0.0, 0.0, 0.08]
            } else {
                [0.0; 4]
            }
        }),
        2.0,
    );
    put(
        "approachcircle",
        canvas(252, 252, |p| {
            if ring(p, 114.0, 123.0) {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                [0.0; 4]
            }
        }),
        2.0,
    );
    for d in 0..10 {
        put(
            &format!("default-{d}"),
            text_image(
                &font,
                &d.to_string(),
                96.0,
                [1.0; 3],
                [0.0, 0.0, 0.0, 0.8],
                4.0,
                52,
            ),
            2.0,
        );
    }
    let score_outline = [0.05, 0.08, 0.2, 0.9];
    for d in 0..10 {
        put(
            &format!("score-{d}"),
            text_image(
                &font,
                &d.to_string(),
                88.0,
                [1.0; 3],
                score_outline,
                4.0,
                60,
            ),
            2.0,
        );
    }
    for (name, c) in [("comma", ","), ("dot", "."), ("percent", "%"), ("x", "x")] {
        put(
            &format!("score-{name}"),
            text_image(&font, c, 88.0, [1.0; 3], score_outline, 4.0, 0),
            2.0,
        );
    }

    // Cursor: glowing yellow ring; middle dot; additive trail.
    put(
        "cursor",
        canvas(128, 128, |p| {
            let d = p.length();
            let glow = (1.0 - ((d - 36.0).abs() / 22.0)).clamp(0.0, 1.0).powi(2);
            let core = if ring(p, 30.0, 42.0) { 1.0 } else { 0.0 };
            over([1.0, 0.95, 0.6, core], [1.0, 0.7, 0.1, glow * 0.8])
        }),
        2.0,
    );
    put(
        "cursormiddle",
        canvas(32, 32, |p| {
            if p.length() < 9.0 {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                [0.0; 4]
            }
        }),
        2.0,
    );
    put(
        "cursortrail",
        canvas(64, 64, |p| {
            let a = (1.0 - p.length() / 30.0).clamp(0.0, 1.0).powi(2);
            [1.0, 0.75, 0.25, a * 0.8]
        }),
        2.0,
    );

    // Slider ball (10 frames, rotating highlight), follow circle, tick, arrow.
    for f in 0..10 {
        let phase = f as f32 / 10.0 * TAU;
        put(
            &format!("sliderb{f}"),
            canvas(256, 256, move |p| {
                let d = p.length();
                if d > 112.0 {
                    return [0.0; 4];
                }
                let hl = Vec2::new(phase.cos(), phase.sin()) * 50.0;
                let k = (1.0 - (p - hl).length() / 70.0).clamp(0.0, 1.0);
                let base = 0.55 + 0.35 * (1.0 - d / 112.0);
                let edge = if d > 100.0 { 0.25 } else { 1.0 };
                let v = (base + 0.4 * k) * edge;
                [v * 0.85, v * 0.9, v, 1.0]
            }),
            2.0,
        );
    }
    put(
        "sliderfollowcircle",
        canvas(512, 512, |p| {
            let d = p.length();
            let glow = (1.0 - ((d - 232.0).abs() / 22.0)).clamp(0.0, 1.0);
            over(
                if ring(p, 226.0, 238.0) {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.0; 4]
                },
                [1.0, 0.6, 0.15, glow * 0.7],
            )
        }),
        2.0,
    );
    put(
        "sliderscorepoint",
        canvas(32, 32, |p| {
            let d = p.length();
            if d < 9.0 {
                [1.0, 1.0, 1.0, 1.0]
            } else if d < 12.0 {
                [0.0, 0.0, 0.0, 0.5]
            } else {
                [0.0; 4]
            }
        }),
        2.0,
    );
    put(
        "reversearrow",
        canvas(128, 128, |p| {
            // Arrow pointing right: shaft + head.
            let shaft = p.x > -44.0 && p.x < 8.0 && p.y.abs() < 11.0;
            let head = p.x >= 0.0 && p.x < 44.0 && p.y.abs() < (44.0 - p.x) * 0.9;
            let body = shaft || head;
            let near = (p.x > -48.0 && p.x < 12.0 && p.y.abs() < 15.0)
                || (p.x >= -4.0 && p.x < 49.0 && p.y.abs() < (49.0 - p.x) * 0.95);
            if body {
                [1.0, 1.0, 1.0, 1.0]
            } else if near {
                [0.0, 0.0, 0.0, 0.6]
            } else {
                [0.0; 4]
            }
        }),
        2.0,
    );
    put(
        "followpoint",
        canvas(40, 16, |p| {
            let a = (1.0 - (p.x.abs() / 18.0).powi(2)).clamp(0.0, 1.0)
                * if p.y.abs() < 3.5 { 1.0 } else { 0.0 };
            [1.0, 1.0, 1.0, a * 0.9]
        }),
        2.0,
    );

    // Judgments.
    put(
        "hit0",
        text_image(
            &font,
            "X",
            120.0,
            [1.0, 0.15, 0.15],
            [0.2, 0.0, 0.0, 0.8],
            5.0,
            0,
        ),
        2.0,
    );
    put(
        "hit50",
        text_image(
            &font,
            "50",
            96.0,
            [1.0, 0.7, 0.2],
            [0.25, 0.12, 0.0, 0.8],
            5.0,
            0,
        ),
        2.0,
    );
    put(
        "hit100",
        text_image(
            &font,
            "100",
            96.0,
            [0.4, 1.0, 0.25],
            [0.0, 0.2, 0.0, 0.8],
            5.0,
            0,
        ),
        2.0,
    );
    put(
        "hit300",
        text_image(
            &font,
            "300",
            96.0,
            [0.35, 0.8, 1.0],
            [0.0, 0.1, 0.25, 0.8],
            5.0,
            0,
        ),
        2.0,
    );

    // Modern spinner (@1x, large).
    put(
        "spinner-bottom",
        canvas(480, 480, |p| {
            let d = p.length();
            if d > 236.0 {
                return [0.0; 4];
            }
            let a = p.y.atan2(p.x);
            let notch = ((a * 12.0 / TAU).fract() < 0.08) && d > 200.0;
            let v = if notch { 0.9 } else { 0.12 + 0.1 * (d / 236.0) };
            [v, v, v * 1.2, 0.85]
        }),
        1.0,
    );
    put(
        "spinner-top",
        canvas(480, 480, |p| {
            let d = p.length();
            let a = p.y.atan2(p.x).rem_euclid(TAU);
            let arc = a < PI * 0.5 || (a > PI && a < PI * 1.5);
            if ring(p, 206.0, 216.0) && arc {
                [1.0, 1.0, 1.0, 1.0]
            } else if ring(p, 150.0, 156.0) {
                [1.0, 1.0, 1.0, 0.6]
            } else if d < 236.0 && d > 230.0 {
                [1.0, 1.0, 1.0, 0.4]
            } else {
                [0.0; 4]
            }
        }),
        1.0,
    );
    put(
        "spinner-middle2",
        canvas(160, 160, |p| {
            let d = p.length();
            if d < 10.0 {
                [1.0, 1.0, 1.0, 1.0]
            } else if ring(p, 60.0, 66.0) && (p.x.abs() < 8.0 || p.y.abs() < 8.0) {
                [1.0, 1.0, 1.0, 0.9]
            } else {
                [0.0; 4]
            }
        }),
        1.0,
    );
    put(
        "spinner-middle",
        canvas(160, 160, |p| {
            if ring(p, 70.0, 76.0) {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                [0.0; 4]
            }
        }),
        1.0,
    );
    put(
        "spinner-glow",
        canvas(520, 520, |p| {
            let k = (1.0 - ((p.length() - 222.0).abs() / 36.0)).clamp(0.0, 1.0);
            [1.0, 1.0, 1.0, k * k]
        }),
        1.0,
    );
    put(
        "spinner-clear",
        text_image(
            &font,
            "CLEAR!",
            60.0,
            [1.0; 3],
            [0.0, 0.0, 0.0, 0.7],
            3.0,
            0,
        ),
        1.0,
    );
    put(
        "spinner-spin",
        text_image(&font, "SPIN!", 50.0, [1.0; 3], [0.0, 0.0, 0.0, 0.7], 3.0, 0),
        1.0,
    );

    // HP bar (new style), key overlay, mod icons.
    put(
        "scorebar-bg",
        canvas(560, 40, |p| {
            let inside = p.x.abs() < 276.0 && p.y.abs() < 16.0;
            if inside {
                [0.05, 0.05, 0.1, 0.75]
            } else {
                [0.0; 4]
            }
        }),
        1.0,
    );
    put(
        "scorebar-colour",
        canvas(536, 14, |p| {
            let k = (p.x + 268.0) / 536.0;
            [
                0.3 + 0.6 * k,
                0.75 + 0.2 * k,
                1.0,
                if p.y.abs() < 5.0 { 1.0 } else { 0.6 },
            ]
        }),
        1.0,
    );
    put(
        "scorebar-marker",
        canvas(40, 40, |p| {
            let a = (1.0 - p.length() / 18.0).clamp(0.0, 1.0);
            [1.0, 1.0, 1.0, a]
        }),
        1.0,
    );
    put(
        "inputoverlay-background",
        canvas(200, 48, |p| {
            if p.x.abs() < 98.0 && p.y.abs() < 22.0 {
                [0.06, 0.06, 0.1, 0.7]
            } else {
                [0.0; 4]
            }
        }),
        1.0,
    );
    put(
        "inputoverlay-key",
        canvas(84, 84, |p| {
            let q = p.abs() - Vec2::splat(28.0);
            let d = q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.0) - 10.0;
            if d < 0.0 {
                let v = 0.88 - 0.12 * (p.y / 38.0);
                [v, v, v, 1.0]
            } else if d < 2.5 {
                [0.0, 0.0, 0.0, 0.6]
            } else {
                [0.0; 4]
            }
        }),
        2.0,
    );
    for (name, label, color) in [
        ("hidden", "HD", [0.95, 0.75, 0.1]),
        ("hardrock", "HR", [0.9, 0.2, 0.2]),
        ("doubletime", "DT", [0.5, 0.35, 0.95]),
        ("flashlight", "FL", [0.3, 0.3, 0.3]),
    ] {
        let mut icon = canvas(132, 92, move |p| {
            let q = p.abs() - Vec2::new(56.0, 36.0);
            let d = q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.0) - 8.0;
            if d < 0.0 {
                [color[0], color[1], color[2], 1.0]
            } else if d < 3.0 {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                [0.0; 4]
            }
        });
        let t = text_image(&font, label, 56.0, [1.0; 3], [0.0, 0.0, 0.0, 0.5], 2.0, 0);
        let ox = (132 - t.width() as i64) / 2;
        let oy = (92 - t.height() as i64) / 2;
        image::imageops::overlay(&mut icon, &t, ox, oy);
        put(&format!("selection-mod-{name}"), icon, 2.0);
    }
    s.ini.name = "demo".into();
    s
}

/// A soft diagonal gradient with a few shapes, standing in for a beatmap
/// background.
pub fn background(width: u32, height: u32) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        let u = x as f32 / width as f32;
        let v = y as f32 / height as f32;
        let c = Vec2::new(u - 0.7, v - 0.35).length();
        let sun = (1.0 - c / 0.25).clamp(0.0, 1.0);
        let r = 0.25 + 0.5 * u + 0.6 * sun;
        let g = 0.3 + 0.3 * v + 0.4 * sun;
        let b = 0.6 - 0.3 * u + 0.2 * v;
        let stripe = if ((u * 12.0 + v * 6.0).fract()) < 0.05 {
            0.1
        } else {
            0.0
        };
        let px = |k: f32| ((k + stripe).clamp(0.0, 1.0) * 255.0) as u8;
        Rgba([px(r), px(g), px(b), 255])
    })
}

// ---------------------------------------------------------------- play

fn samples() -> Samples {
    Samples {
        sample_set: SampleSet::Normal,
        addition_set: SampleSet::Normal,
        sounds: 1,
        volume: 0.8,
        custom_index: 0,
        filename: None,
    }
}

/// Sample a cubic Bézier into a polyline.
fn bezier(p: [Vec2; 4], n: usize) -> Vec<Vec2> {
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            p[0] * u * u * u + p[1] * 3.0 * u * u * t + p[2] * 3.0 * u * t * t + p[3] * t * t * t
        })
        .collect()
}

fn path_length(p: &[Vec2]) -> f32 {
    p.windows(2).map(|w| w[0].distance(w[1])).sum()
}

enum Spec {
    Circle(Vec2),
    Slider(Vec<Vec2>, u32),
    Spinner(f64),
}

/// Deterministic pseudo-random in [0, 1).
fn rand01(i: usize, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65536.0
}

/// A ~24 s synthetic play (no mods; pass `mods` to see Hidden / Flashlight).
pub fn simulation_with_mods(mods: Mods) -> Simulation {
    let beat = 60000.0 / 180.0;
    let cs = 4.0f32;
    let ar = 9.0f32;
    let od = 8.0f32;
    let preempt = 1200.0 - 750.0 * (ar as f64 - 5.0) / 5.0;
    let difficulty = Difficulty {
        cs,
        ar,
        od,
        hp: 5.0,
        radius: 54.4 - 4.48 * cs,
        preempt,
        fade_in: 400.0 * (preempt / 450.0).min(1.0),
        window_300: 80.0 - 6.0 * od as f64,
        window_100: 140.0 - 8.0 * od as f64,
        window_50: 200.0 - 10.0 * od as f64,
        clock_rate: mods.clock_rate(),
    };
    let v = 140.0 / beat as f32; // slider velocity, osu px per ms

    // (time in beats, new combo, spec)
    let mut specs: Vec<(f64, bool, Spec)> = vec![
        (4.0, true, Spec::Circle(Vec2::new(100.0, 100.0))),
        (5.0, false, Spec::Circle(Vec2::new(250.0, 80.0))),
        (6.0, false, Spec::Circle(Vec2::new(400.0, 120.0))),
        (7.0, false, Spec::Circle(Vec2::new(380.0, 280.0))),
        (
            8.0,
            true,
            Spec::Slider(
                bezier(
                    [
                        Vec2::new(120.0, 300.0),
                        Vec2::new(160.0, 180.0),
                        Vec2::new(260.0, 330.0),
                        Vec2::new(330.0, 220.0),
                    ],
                    64,
                ),
                1,
            ),
        ),
        (10.0, false, Spec::Circle(Vec2::new(440.0, 200.0))),
        (
            11.0,
            false,
            Spec::Slider(
                bezier(
                    [
                        Vec2::new(420.0, 60.0),
                        Vec2::new(360.0, 40.0),
                        Vec2::new(300.0, 120.0),
                        Vec2::new(230.0, 70.0),
                    ],
                    48,
                ),
                3,
            ),
        ),
        (15.0, true, Spec::Circle(Vec2::new(100.0, 200.0))),
    ];
    // A stream.
    for k in 0..6 {
        let a = k as f32 * 0.5;
        specs.push((
            16.0 + k as f64 * 0.5,
            false,
            Spec::Circle(Vec2::new(
                150.0 + 40.0 * k as f32,
                260.0 - 30.0 * a.sin() * 2.0,
            )),
        ));
    }
    specs.push((
        19.0,
        true,
        Spec::Slider(
            {
                // A long arc around the centre.
                (0..=80)
                    .map(|i| {
                        let t = i as f32 / 80.0 * PI * 1.25 + 0.3;
                        Vec2::new(256.0 + 150.0 * t.cos(), 192.0 + 130.0 * t.sin())
                    })
                    .collect()
            },
            1,
        ),
    ));
    specs.push((24.0, false, Spec::Circle(Vec2::new(256.0, 60.0))));
    specs.push((25.0, true, Spec::Spinner(beat * 8.0)));
    // After a break.
    specs.push((44.0, true, Spec::Circle(Vec2::new(80.0, 320.0))));
    specs.push((45.0, false, Spec::Circle(Vec2::new(200.0, 340.0))));
    specs.push((
        46.0,
        false,
        Spec::Slider(
            bezier(
                [
                    Vec2::new(300.0, 330.0),
                    Vec2::new(380.0, 330.0),
                    Vec2::new(380.0, 250.0),
                    Vec2::new(450.0, 240.0),
                ],
                40,
            ),
            2,
        ),
    ));
    specs.push((49.0, true, Spec::Circle(Vec2::new(420.0, 90.0))));
    specs.push((50.0, false, Spec::Circle(Vec2::new(300.0, 140.0))));
    specs.push((51.0, false, Spec::Circle(Vec2::new(180.0, 90.0))));
    specs.push((
        52.0,
        false,
        Spec::Slider(
            bezier(
                [
                    Vec2::new(90.0, 150.0),
                    Vec2::new(60.0, 250.0),
                    Vec2::new(160.0, 260.0),
                    Vec2::new(200.0, 200.0),
                ],
                40,
            ),
            1,
        ),
    ));
    specs.push((54.0, true, Spec::Circle(Vec2::new(300.0, 250.0))));
    specs.push((55.0, false, Spec::Circle(Vec2::new(380.0, 300.0))));
    specs.push((56.0, false, Spec::Circle(Vec2::new(460.0, 220.0))));
    specs.push((57.0, false, Spec::Circle(Vec2::new(256.0, 192.0))));

    let mut objects = Vec::new();
    let mut combo_number = 0;
    let mut color_index = 0usize;
    for (i, (beat_t, nc, spec)) in specs.into_iter().enumerate() {
        let start = 500.0 + beat_t * beat;
        let new_combo = nc || i == 0;
        if new_combo {
            combo_number = 0;
            if i > 0 {
                color_index += 1;
            }
        }
        combo_number += 1;
        let (kind, end_time, pos, end_pos) = match spec {
            Spec::Circle(p) => (ObjectKind::Circle, start, p, p),
            Spec::Spinner(d) => (
                ObjectKind::Spinner,
                start + d,
                Vec2::new(256.0, 192.0),
                Vec2::new(256.0, 192.0),
            ),
            Spec::Slider(path, spans) => {
                let length = path_length(&path);
                let span_duration = (length / v) as f64;
                let tick_px = 140.0f32 / 2.0;
                let probe = SliderData {
                    path: path.clone(),
                    spans,
                    span_duration,
                    length: length as f64,
                    ticks: vec![],
                    node_samples: vec![],
                };
                let mut ticks = Vec::new();
                for s in 0..spans {
                    let mut d = tick_px;
                    while d < length - 10.0 {
                        let f = d / length;
                        let progress = if s % 2 == 0 { f } else { 1.0 - f };
                        ticks.push(SliderTick {
                            time: start + (s as f64 + f as f64) * span_duration,
                            pos: probe.position_at_progress(progress),
                            span: s,
                        });
                        d += tick_px;
                    }
                }
                ticks.sort_by(|a, b| a.time.total_cmp(&b.time));
                let end_pos = if spans % 2 == 1 {
                    *path.last().unwrap()
                } else {
                    path[0]
                };
                let head = path[0];
                let data = SliderData {
                    path,
                    spans,
                    span_duration,
                    length: length as f64,
                    ticks,
                    node_samples: vec![samples(); spans as usize + 1],
                };
                (
                    ObjectKind::Slider(data),
                    start + span_duration * spans as f64,
                    head,
                    end_pos,
                )
            }
        };
        objects.push(HitObject {
            index: i,
            start_time: start,
            end_time,
            pos,
            end_pos,
            stack_height: 0,
            new_combo,
            combo_number,
            combo_color_index: color_index,
            kind,
            samples: samples(),
        });
    }

    // Results: mostly 300s, some 100s / 50s, two misses, one early release.
    let mut results = Vec::new();
    let mut events = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        let r = rand01(i, 1);
        let judgment = if i == 9 || i == 22 {
            Judgment::Miss
        } else if i % 7 == 3 {
            Judgment::Ok
        } else if i % 11 == 5 {
            Judgment::Meh
        } else {
            Judgment::Great
        };
        let window = match judgment {
            Judgment::Great => difficulty.window_300,
            Judgment::Ok => difficulty.window_100,
            _ => difficulty.window_50,
        };
        let error = (r as f64 * 2.0 - 1.0) * window * 0.9;
        let hit_time =
            (judgment != Judgment::Miss && !o.is_spinner()).then_some(o.start_time + error);
        let mut slider = None;
        let mut spinner = None;
        let judged_at = match &o.kind {
            ObjectKind::Circle => hit_time.unwrap_or(o.start_time + difficulty.window_50),
            ObjectKind::Slider(d) => {
                let release = if i == 14 {
                    o.start_time + (o.end_time - o.start_time) * 0.6
                } else {
                    o.end_time
                };
                let tracking = match hit_time {
                    Some(h) => vec![(h, release)],
                    None => vec![],
                };
                let ticks_hit: Vec<bool> = d
                    .ticks
                    .iter()
                    .map(|t| hit_time.is_some() && t.time <= release)
                    .collect();
                for (t, hit) in d.ticks.iter().zip(&ticks_hit) {
                    events.push(GameEvent {
                        time: t.time,
                        object: i,
                        kind: EventKind::SliderTick { hit: *hit },
                        pos: t.pos,
                        hit_error: None,
                    });
                }
                slider = Some(SliderResult {
                    ticks_hit,
                    repeats_hit: vec![hit_time.is_some(); d.spans as usize - 1],
                    end_hit: hit_time.is_some() && release >= o.end_time,
                    tracking,
                });
                o.end_time
            }
            ObjectKind::Spinner => {
                let mut rotation = Vec::new();
                let mut t = o.start_time;
                let mut angle = 0.0f32;
                let mut bonus = 0;
                let required = ((o.end_time - o.start_time) / 1000.0 * 1.6) as f32;
                while t <= o.end_time {
                    rotation.push((t, angle));
                    let rpm = 120.0 + 300.0 * ((t - o.start_time) / 600.0).min(1.0) as f32;
                    angle += rpm * TAU / 60000.0 * 16.0;
                    let spins = angle / TAU;
                    if spins >= required + 1.0 + bonus as f32 {
                        bonus += 1;
                        events.push(GameEvent {
                            time: t,
                            object: i,
                            kind: EventKind::SpinnerBonus,
                            pos: o.pos,
                            hit_error: None,
                        });
                    }
                    t += 16.0;
                }
                spinner = Some(SpinnerResult {
                    rotation,
                    spins_required: required,
                    spins: angle / TAU,
                    bonus_spins: bonus,
                });
                o.end_time
            }
        };
        if let Some(h) = hit_time {
            events.push(GameEvent {
                time: h,
                object: i,
                kind: EventKind::HeadHit,
                pos: o.pos,
                hit_error: Some(error),
            });
        }
        events.push(GameEvent {
            time: judged_at,
            object: i,
            kind: EventKind::Judgment(judgment),
            pos: o.end_pos,
            hit_error: None,
        });
        results.push(ObjectResult {
            judgment,
            judged_at,
            hit_time,
            hit_error: hit_time.map(|_| error),
            head_judgment: judgment,
            slider,
            spinner,
        });
    }
    events.sort_by(|a, b| a.time.total_cmp(&b.time));

    // Stats timeline from the judgments.
    let mut stats = Vec::new();
    let mut pp = Vec::new();
    let mut s = Stats {
        accuracy: 1.0,
        hp: 1.0,
        ..Default::default()
    };
    for e in &events {
        let j = match e.kind {
            EventKind::Judgment(j) => j,
            // A missed slider tick breaks the combo (a slider break).
            EventKind::SliderTick { hit: false } if s.combo > 0 => {
                s.combo = 0;
                stats.push((e.time, s));
                continue;
            }
            _ => continue,
        };
        match j {
            Judgment::Great => s.n300 += 1,
            Judgment::Ok => s.n100 += 1,
            Judgment::Meh => s.n50 += 1,
            Judgment::Miss => s.nmiss += 1,
        }
        if j == Judgment::Miss {
            s.combo = 0;
            s.hp = (s.hp - 0.2).max(0.0);
        } else {
            s.combo += 1;
            s.hp = (s.hp + if j == Judgment::Great { 0.06 } else { 0.02 }).min(1.0);
            s.score += j.score() as u64 * (1 + s.combo as u64 / 2);
        }
        s.max_combo = s.max_combo.max(s.combo);
        let n = (s.n300 + s.n100 + s.n50 + s.nmiss) as f64;
        s.accuracy =
            (300.0 * s.n300 as f64 + 100.0 * s.n100 as f64 + 50.0 * s.n50 as f64) / (300.0 * n);
        stats.push((e.time, s));
        pp.push((e.time, s.score as f64 / 120.0 * s.accuracy));
    }
    // HP drains slowly between hits.
    let final_stats = s;

    // Auto-cursor keyframes: arrive on each object at its hit time.
    let mut keyframes: Vec<(f64, Vec2)> = vec![(0.0, Vec2::new(256.0, 300.0))];
    let mut presses: Vec<(f64, f64, bool)> = Vec::new(); // (down, up, right button)
    for (i, o) in objects.iter().enumerate() {
        let r = &results[i];
        let t_hit = r.hit_time.unwrap_or(o.start_time + 40.0);
        let right = i % 2 == 1;
        match &o.kind {
            ObjectKind::Circle => {
                let off = if r.judgment == Judgment::Miss {
                    Vec2::new(70.0, -40.0)
                } else {
                    Vec2::new(rand01(i, 2) - 0.5, rand01(i, 3) - 0.5) * 30.0
                };
                keyframes.push((t_hit, o.pos + off));
                presses.push((t_hit, t_hit + 60.0, right));
            }
            ObjectKind::Slider(d) => {
                keyframes.push((t_hit, o.pos));
                let release = r
                    .slider
                    .as_ref()
                    .and_then(|s| s.tracking.first().map(|t| t.1))
                    .unwrap_or(o.end_time);
                let mut t = o.start_time.max(t_hit);
                while t < o.end_time {
                    let p = d.ball_position(o.start_time, t);
                    let p = if t > release {
                        p + Vec2::new(60.0, 50.0) * ((t - release) / 200.0).min(1.0) as f32
                    } else {
                        p
                    };
                    keyframes.push((t, p));
                    t += 16.0;
                }
                keyframes.push((o.end_time, d.ball_position(o.start_time, o.end_time)));
                presses.push((t_hit, release.max(t_hit + 30.0), right));
            }
            ObjectKind::Spinner => {
                let mut t = o.start_time;
                let mut a = 0.0f32;
                while t <= o.end_time {
                    keyframes.push((
                        t,
                        Vec2::new(256.0, 192.0) + Vec2::new(a.cos(), a.sin()) * 70.0,
                    ));
                    a += 0.5;
                    t += 16.0;
                }
                presses.push((o.start_time, o.end_time, false));
            }
        }
    }
    keyframes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let last_time = objects.last().map(|o| o.end_time).unwrap_or(0.0) + 2000.0;
    let mut frames = Vec::new();
    let mut t = 0.0;
    let mut k = 0;
    while t <= last_time {
        while k + 1 < keyframes.len() && keyframes[k + 1].0 <= t {
            k += 1;
        }
        let (ta, pa) = keyframes[k];
        let pos = if k + 1 < keyframes.len() {
            let (tb, pb) = keyframes[k + 1];
            let u = ((t - ta) / (tb - ta).max(1.0)).clamp(0.0, 1.0) as f32;
            let s = u * u * (3.0 - 2.0 * u);
            pa.lerp(pb, s)
        } else {
            pa
        };
        let mut keys = 0;
        for &(down, up, right) in &presses {
            if t >= down && t < up {
                keys |= if right {
                    Keys::K2 | Keys::M2
                } else {
                    Keys::K1 | Keys::M1
                };
            }
        }
        frames.push(ReplayFrame {
            time: t,
            x: pos.x,
            y: pos.y,
            keys: Keys(keys),
        });
        t += 16.0;
    }

    let mod_acronyms = mods.acronyms().into_iter().map(String::from).collect();
    let max_combo = objects.len() as u32;
    Simulation {
        info: BeatmapInfo {
            title: "Synthetic Sunrise".into(),
            title_unicode: String::new(),
            artist: "osu-renderer".into(),
            artist_unicode: String::new(),
            version: "Demo".into(),
            creator: "osu-replay".into(),
            beatmap_id: 0,
            beatmapset_id: 0,
            audio_file: String::new(),
            background_file: None,
            audio_lead_in: 0.0,
            preview_time: 0.0,
            combo_colors: vec![
                [255, 128, 64],
                [72, 200, 255],
                [160, 255, 96],
                [255, 96, 200],
            ],
            slider_border: None,
            slider_track_override: None,
            breaks: vec![(500.0 + 34.5 * beat, 500.0 + 42.5 * beat)],
            stars: 4.2,
            max_combo,
            main_beat_length: beat,
            timing_points: vec![osu_sim::TimingPoint {
                time: 500.0,
                beat_length: beat,
                meter: 4,
            }],
            // Kiai over the stream and the long slider.
            kiai: vec![(500.0 + 16.0 * beat, 500.0 + 25.0 * beat)],
            strains: demo_strains(&objects),
        },
        mods,
        mod_acronyms,
        ruleset: Ruleset::Stable,
        difficulty,
        objects,
        results,
        events,
        hitsounds: Vec::new(),
        frames,
        stats,
        pp,
        final_pp: final_stats.score as f64 / 120.0 * final_stats.accuracy,
        final_stats,
        grade: Grade::A,
    }
}

/// Stand-in strain graph for the synthetic map: object density per 400 ms
/// section, smoothed (the demo map has no .osu for rosu-pp to rate).
fn demo_strains(objects: &[HitObject]) -> osu_sim::StrainGraph {
    let section = 400.0;
    let start = objects.first().map_or(0.0, |o| o.start_time);
    let end = objects.iter().map(|o| o.end_time).fold(start, f64::max);
    let n = ((end - start) / section).ceil() as usize + 1;
    let mut density = vec![0.0f64; n];
    for o in objects {
        let i = ((o.start_time - start) / section) as usize;
        density[i.min(n - 1)] += 1.0;
    }
    let mut peaks = vec![0.0; n];
    let mut decayed = 0.0;
    for (p, d) in peaks.iter_mut().zip(&density) {
        decayed = decayed * 0.7 + d;
        *p = decayed;
    }
    osu_sim::StrainGraph {
        start,
        section,
        peaks,
    }
}

/// [`simulation_with_mods`] without mods.
pub fn simulation() -> Simulation {
    simulation_with_mods(Mods::default())
}

/// Map times of interesting instants of [`simulation`]: (label, time).
pub fn key_instants(sim: &Simulation) -> Vec<(&'static str, f64)> {
    let o = &sim.objects;
    let find = |pred: &dyn Fn(&HitObject) -> bool| o.iter().position(pred).unwrap_or(0);
    let first = o[0].start_time;
    let repeat_slider = find(&|h| h.slider().is_some_and(|s| s.spans >= 3));
    let rs = &o[repeat_slider];
    let spinner = find(&|h| h.is_spinner());
    let sp = &o[spinner];
    let stream = 9;
    vec![
        ("intro", first - 300.0),
        ("circles", o[2].start_time - 60.0),
        ("slider-snaking", o[4].start_time - 250.0),
        (
            "slider-repeat-mid-follow",
            rs.start_time + rs.slider().unwrap().span_duration * 1.5,
        ),
        ("stream-miss", o[stream].start_time + 200.0),
        ("long-slider", o[14].start_time + 600.0),
        (
            "spinner",
            sp.start_time + (sp.end_time - sp.start_time) * 0.7,
        ),
        ("break", sim.info.breaks[0].0 + 1500.0),
        ("late", o[o.len() - 3].start_time),
    ]
}
