//! Procedurally generated built-in default osu! skin (all textures at `@2x`).

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::sync::{Arc, OnceLock};

use ab_glyph::FontRef;
use image::RgbaImage;

use crate::canvas::{
    Color, TextStyle, blend_over, draw_styled_text, draw_text_left, fill_pixels, sdf_cov,
    sdf_hexagon, sdf_rounded_box, sdf_segment, smoothstep,
};
use crate::sounds::generate_builtin_sounds;
use crate::{Skin, SkinIni, Texture, fonts};

static BUILTIN_SKIN: OnceLock<Arc<Skin>> = OnceLock::new();

/// Return a shared reference to the cached built-in default skin.
pub fn builtin_arc() -> Arc<Skin> {
    Arc::clone(BUILTIN_SKIN.get_or_init(|| Arc::new(load_baked_builtin_skin())))
}

/// Return a cloned handle to the cached built-in default skin (cheap: textures
/// and sounds are `Arc`-backed).
pub fn builtin_skin() -> Skin {
    (*builtin_arc()).clone()
}

/// The built-in skin from the pre-baked pixel blob (see `bake.rs`): ~10 ms.
fn load_baked_builtin_skin() -> Skin {
    let (textures, sounds) = crate::bake::unbake(crate::bake::BAKED);
    Skin {
        ini: builtin_ini(),
        textures,
        sounds,
        fallback: None,
    }
}

/// `skin.ini` values of the built-in skin (kept in code: tiny, and the baked blob holds pixels only).
pub fn builtin_ini() -> SkinIni {
    SkinIni {
        name: "osu-replay Default".into(),
        author: "osu-replay".into(),
        version: 2.7,
        animation_framerate: None,
        cursor_centre: true,
        cursor_expand: true,
        cursor_rotate: false,
        cursor_trail_rotate: false,
        hit_circle_overlay_above_number: true,
        slider_ball_flip: false,
        allow_slider_ball_tint: false,
        spinner_fade_playfield: false,
        spinner_no_blink: false,
        layered_hit_sounds: true,
        combo_colors: vec![
            [64, 196, 255],  // Sky cyan
            [255, 102, 170], // osu! pink
            [255, 198, 56],  // Warm gold
            [92, 226, 138],  // Fresh mint
        ],
        slider_border: [255, 255, 255],
        slider_track_override: None,
        slider_ball: None,
        spinner_background: None,
        star_break_additive: [255, 182, 193],
        input_overlay_text: [22, 28, 42],
        hit_circle_prefix: "default".into(),
        hit_circle_overlap: 4,
        score_prefix: "score".into(),
        score_overlap: 2,
        combo_prefix: "score".into(),
        combo_overlap: 2,
    }
}

/// Generate the built-in skin from scratch (slow: ~0.4 s). Only used to bake
/// `assets/builtin.bin` and to check that it is up to date.
pub fn generate_builtin_skin() -> Skin {
    let bold = FontRef::try_from_slice(fonts::BOLD).expect("bundled Exo2-Bold.ttf is valid");

    let mut textures: HashMap<String, Texture> = HashMap::with_capacity(110);
    let mut put = |name: &str, img: RgbaImage| {
        textures.insert(name.to_string(), Texture::new(img, 2.0));
    };

    // --- Hit circles & approach circle (256x256 @2x = 128x128 @1x) ---
    put("hitcircle", gen_hitcircle());
    put("hitcircleoverlay", gen_hitcircleoverlay());
    put("approachcircle", gen_approachcircle());

    // --- Sliders ---
    let sliderb_img = gen_sliderb();
    put("sliderfollowcircle", gen_sliderfollowcircle());
    put("sliderscorepoint", gen_sliderscorepoint());
    put("reversearrow", gen_reversearrow());
    put("followpoint", gen_followpoint());

    // --- Cursor ---
    put("cursor", gen_cursor());
    put("cursortrail", gen_cursortrail());

    // --- Lighting & hit judgments ---
    put("lighting", gen_lighting());
    put("hit0", gen_hit0());
    put(
        "hit50",
        gen_hit_judgment(
            &bold,
            "50",
            114.0,
            Color::rgb_u8(255, 232, 138),
            Color::rgb_u8(255, 134, 28),
            Color::rgba_u8(255, 145, 30, 140),
            false,
        ),
    );
    put(
        "hit100",
        gen_hit_judgment(
            &bold,
            "100",
            104.0,
            Color::rgb_u8(190, 255, 196),
            Color::rgb_u8(46, 217, 82),
            Color::rgba_u8(54, 224, 92, 145),
            false,
        ),
    );
    put(
        "hit100k",
        gen_hit_judgment(
            &bold,
            "100",
            104.0,
            Color::rgb_u8(230, 255, 178),
            Color::rgb_u8(52, 230, 118),
            Color::rgba_u8(140, 255, 110, 175),
            true,
        ),
    );
    put(
        "hit300",
        gen_hit_judgment(
            &bold,
            "300",
            104.0,
            Color::rgb_u8(232, 251, 255),
            Color::rgb_u8(44, 186, 255),
            Color::rgba_u8(56, 198, 255, 155),
            false,
        ),
    );
    put(
        "hit300k",
        gen_hit_judgment(
            &bold,
            "300",
            104.0,
            Color::rgb_u8(245, 253, 255),
            Color::rgb_u8(84, 214, 255),
            Color::rgba_u8(120, 230, 255, 180),
            true,
        ),
    );
    put(
        "hit300g",
        gen_hit_judgment(
            &bold,
            "300",
            104.0,
            Color::rgb_u8(255, 248, 186),
            Color::rgb_u8(72, 212, 255),
            Color::rgba_u8(255, 218, 92, 190),
            true,
        ),
    );

    // --- Modern spinner (768x768 @2x = 384x384 @1x) ---
    put("spinner-bottom", gen_spinner_bottom());
    put("spinner-top", gen_spinner_top());
    put("spinner-middle", gen_spinner_middle());
    put("spinner-middle2", gen_spinner_middle2());
    put("spinner-glow", gen_spinner_glow());
    put("spinner-approachcircle", gen_spinner_approachcircle());
    put("spinner-rpm", gen_spinner_rpm(&bold));
    put(
        "spinner-clear",
        gen_spinner_banner(
            &bold,
            560,
            140,
            "CLEAR!",
            Color::rgb_u8(214, 255, 245),
            Color::rgb_u8(42, 232, 162),
            Color::rgba_u8(48, 240, 175, 175),
        ),
    );
    put(
        "spinner-spin",
        gen_spinner_banner(
            &bold,
            440,
            140,
            "SPIN!",
            Color::rgb_u8(255, 255, 255),
            Color::rgb_u8(88, 206, 255),
            Color::rgba_u8(76, 198, 255, 175),
        ),
    );

    // --- Hit circle digits (default-0..9) ---
    for d in 0..=9 {
        let label = d.to_string();
        put(&format!("default-{d}"), gen_circle_digit(&bold, &label));
    }

    // --- Score / combo font (score-0..9, comma, dot, percent, x) ---
    for d in 0..=9 {
        let label = d.to_string();
        put(
            &format!("score-{d}"),
            gen_score_glyph(&bold, 48, 84, &label, 72.0),
        );
    }
    put("score-comma", gen_score_glyph(&bold, 22, 84, ",", 72.0));
    put("score-dot", gen_score_glyph(&bold, 22, 84, ".", 72.0));
    put("score-percent", gen_score_glyph(&bold, 62, 84, "%", 66.0));
    put("score-x", gen_score_glyph(&bold, 44, 84, "x", 68.0));

    // --- HP bar ---
    put("scorebar-bg", gen_scorebar_bg());
    put("scorebar-colour", gen_scorebar_colour());

    // --- Input overlay ---
    put("inputoverlay-key", gen_inputoverlay_key());
    put("inputoverlay-background", gen_inputoverlay_background());

    // --- Mod icons ---
    let mods: &[(&str, &str, Color, Color)] = &[
        // Difficulty reduction (cool greens & teals)
        (
            "easy",
            "EZ",
            Color::rgb_u8(76, 214, 114),
            Color::rgb_u8(30, 142, 74),
        ),
        (
            "nofail",
            "NF",
            Color::rgb_u8(72, 192, 240),
            Color::rgb_u8(34, 118, 184),
        ),
        (
            "halftime",
            "HT",
            Color::rgb_u8(84, 210, 196),
            Color::rgb_u8(34, 134, 140),
        ),
        // Difficulty increase (warm reds, oranges, golds, purples)
        (
            "hardrock",
            "HR",
            Color::rgb_u8(255, 92, 108),
            Color::rgb_u8(186, 32, 58),
        ),
        (
            "suddendeath",
            "SD",
            Color::rgb_u8(255, 134, 68),
            Color::rgb_u8(194, 62, 28),
        ),
        (
            "perfect",
            "PF",
            Color::rgb_u8(255, 206, 72),
            Color::rgb_u8(204, 132, 22),
        ),
        (
            "doubletime",
            "DT",
            Color::rgb_u8(176, 112, 255),
            Color::rgb_u8(108, 48, 204),
        ),
        (
            "nightcore",
            "NC",
            Color::rgb_u8(255, 104, 212),
            Color::rgb_u8(184, 40, 152),
        ),
        (
            "hidden",
            "HD",
            Color::rgb_u8(255, 186, 72),
            Color::rgb_u8(202, 114, 26),
        ),
        (
            "fadein",
            "FI",
            Color::rgb_u8(245, 174, 88),
            Color::rgb_u8(184, 98, 34),
        ),
        (
            "flashlight",
            "FL",
            Color::rgb_u8(136, 112, 240),
            Color::rgb_u8(62, 46, 154),
        ),
        // Automation & special (sky blues, indigos, slates)
        (
            "relax",
            "RX",
            Color::rgb_u8(88, 176, 255),
            Color::rgb_u8(38, 98, 198),
        ),
        (
            "relax2",
            "AP",
            Color::rgb_u8(102, 158, 255),
            Color::rgb_u8(48, 86, 192),
        ),
        (
            "spunout",
            "SO",
            Color::rgb_u8(94, 202, 224),
            Color::rgb_u8(40, 126, 156),
        ),
        (
            "autoplay",
            "AT",
            Color::rgb_u8(80, 220, 255),
            Color::rgb_u8(34, 136, 206),
        ),
        (
            "cinema",
            "CN",
            Color::rgb_u8(152, 136, 255),
            Color::rgb_u8(84, 66, 188),
        ),
        (
            "scorev2",
            "V2",
            Color::rgb_u8(78, 214, 168),
            Color::rgb_u8(32, 138, 108),
        ),
        (
            "touchdevice",
            "TD",
            Color::rgb_u8(136, 176, 210),
            Color::rgb_u8(72, 104, 138),
        ),
        (
            "mirror",
            "MR",
            Color::rgb_u8(126, 196, 255),
            Color::rgb_u8(72, 110, 214),
        ),
        (
            "target",
            "TP",
            Color::rgb_u8(255, 122, 136),
            Color::rgb_u8(186, 56, 84),
        ),
    ];
    for &(key, code, top, bot) in mods {
        put(
            &format!("selection-mod-{key}"),
            gen_mod_icon(&bold, code, top, bot),
        );
    }

    // --- Ranking grade letters ---
    let grades: &[(&str, &str, Color, Color, Color)] = &[
        (
            "xh",
            "SS",
            Color::rgb_u8(255, 255, 255),
            Color::rgb_u8(188, 206, 226),
            Color::rgba_u8(215, 232, 255, 175),
        ),
        (
            "x",
            "SS",
            Color::rgb_u8(255, 248, 176),
            Color::rgb_u8(255, 182, 34),
            Color::rgba_u8(255, 198, 52, 180),
        ),
        (
            "sh",
            "S",
            Color::rgb_u8(255, 255, 255),
            Color::rgb_u8(188, 206, 226),
            Color::rgba_u8(215, 232, 255, 175),
        ),
        (
            "s",
            "S",
            Color::rgb_u8(255, 248, 176),
            Color::rgb_u8(255, 182, 34),
            Color::rgba_u8(255, 198, 52, 180),
        ),
        (
            "a",
            "A",
            Color::rgb_u8(178, 255, 192),
            Color::rgb_u8(46, 214, 92),
            Color::rgba_u8(54, 224, 104, 165),
        ),
        (
            "b",
            "B",
            Color::rgb_u8(176, 226, 255),
            Color::rgb_u8(54, 146, 255),
            Color::rgba_u8(62, 158, 255, 165),
        ),
        (
            "c",
            "C",
            Color::rgb_u8(236, 186, 255),
            Color::rgb_u8(184, 72, 245),
            Color::rgba_u8(196, 88, 255, 165),
        ),
        (
            "d",
            "D",
            Color::rgb_u8(255, 186, 192),
            Color::rgb_u8(236, 56, 76),
            Color::rgba_u8(245, 68, 86, 165),
        ),
    ];
    for &(key, glyph, top, bot, glow) in grades {
        put(
            &format!("ranking-{key}"),
            gen_grade(&bold, (200, 240), glyph, top, bot, glow, false),
        );
        put(
            &format!("ranking-{key}-small"),
            gen_grade(&bold, (72, 84), glyph, top, bot, glow, true),
        );
    }

    drop(put);
    let sliderb_tex = Texture::new(sliderb_img, 2.0);
    textures.insert("sliderb".to_string(), sliderb_tex.clone());
    textures.insert("sliderb0".to_string(), sliderb_tex);

    let ini = builtin_ini();

    Skin {
        ini,
        textures,
        sounds: generate_builtin_sounds(),
        fallback: None,
    }
}

/// Tinted base disc (white/greyscale so combo colour multiplication looks clean & vibrant).
fn gen_hitcircle() -> RgbaImage {
    let size = 256;
    let c = 128.0f32;
    let radius = 114.0f32;
    fill_pixels(size, size, |x, y| {
        let dx = x - c;
        let dy = y - c;
        let r = dx.hypot(dy);
        let alpha = sdf_cov(r - radius);
        if alpha <= 0.0 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }
        let u = (r / radius).clamp(0.0, 1.0);
        // Subtle radial shading with slight top-left lift
        let light = ((dx * -0.25 + dy * -0.45) / radius).clamp(-1.0, 1.0) * 0.05;
        let lum = (0.98 - 0.18 * u * u + light).clamp(0.72, 1.0);
        Color::rgba(lum, lum, lum, alpha * 0.94)
    })
}

/// Un-tinted crisp white outer ring + subtle dark rim contrast + soft top sheen.
fn gen_hitcircleoverlay() -> RgbaImage {
    let size = 256;
    let c = 128.0f32;
    let inner_r = 102.0f32;
    let outer_r = 118.0f32;
    fill_pixels(size, size, |x, y| {
        let dx = x - c;
        let dy = y - c;
        let r = dx.hypot(dy);

        // Outer soft dark rim for contrast against bright backgrounds
        let shadow_a = if r > outer_r - 1.0 && r < outer_r + 8.0 {
            let t = ((r - outer_r) / 8.0).clamp(0.0, 1.0);
            (1.0 - t) * (1.0 - t) * 0.42
        } else {
            0.0
        };

        // Subtle inner edge bevel inside the ring
        let inner_bevel_a = if r > inner_r - 5.0 && r <= inner_r + 1.0 {
            let t = ((inner_r - r) / 5.0).clamp(0.0, 1.0);
            (1.0 - t) * 0.22
        } else {
            0.0
        };

        // Crisp pure-white ring
        let ring_d = (r - (inner_r + outer_r) * 0.5).abs() - (outer_r - inner_r) * 0.5;
        let ring_a = sdf_cov(ring_d);

        // Delicate glossy upper crescent inside the circle
        let gloss_a = if r < inner_r - 2.0 {
            let gy = (dy + inner_r * 0.55) / (inner_r * 0.72);
            let gx = dx / (inner_r * 0.88);
            let ellipse = gx * gx + gy * gy;
            let fade = smoothstep(1.0, 0.2, ellipse) * smoothstep(15.0, -inner_r * 0.65, dy);
            fade * 0.11
        } else {
            0.0
        };

        let mut col = Color::rgba(0.0, 0.0, 0.0, 0.0);
        let dark_a = shadow_a.max(inner_bevel_a);
        if dark_a > 0.0 {
            col = Color::rgba(0.03, 0.05, 0.09, dark_a);
        }
        if gloss_a > 0.0 {
            let out_a = gloss_a + col.a * (1.0 - gloss_a);
            if out_a > 1e-5 {
                col = Color::rgba(
                    (1.0 * gloss_a + col.r * col.a * (1.0 - gloss_a)) / out_a,
                    (1.0 * gloss_a + col.g * col.a * (1.0 - gloss_a)) / out_a,
                    (1.0 * gloss_a + col.b * col.a * (1.0 - gloss_a)) / out_a,
                    out_a,
                );
            }
        }
        if ring_a > 0.0 {
            let out_a = ring_a + col.a * (1.0 - ring_a);
            if out_a > 1e-5 {
                col = Color::rgba(
                    (1.0 * ring_a + col.r * col.a * (1.0 - ring_a)) / out_a,
                    (1.0 * ring_a + col.g * col.a * (1.0 - ring_a)) / out_a,
                    (1.0 * ring_a + col.b * col.a * (1.0 - ring_a)) / out_a,
                    out_a,
                );
            }
        }
        col
    })
}

/// Tinted crisp approach ring (pure white so combo tint applies cleanly).
fn gen_approachcircle() -> RgbaImage {
    let size = 256;
    let c = 128.0f32;
    let mid_r = 114.0f32;
    let half_w = 4.6f32;
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        let d = (r - mid_r).abs() - half_w;
        let core = sdf_cov(d);
        let glow = (-(d.max(0.0) * d.max(0.0)) / 18.0).exp() * 0.24;
        let a = core.max(glow);
        Color::rgba(1.0, 1.0, 1.0, a)
    })
}

/// Clean modern slider ball (256x256 @2x).
fn gen_sliderb() -> RgbaImage {
    let size = 256;
    let c = 128.0f32;
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        let outer_shadow = if r > 116.0 && r < 124.0 {
            let t = ((r - 116.0) / 8.0).clamp(0.0, 1.0);
            (1.0 - t) * (1.0 - t) * 0.36
        } else {
            0.0
        };
        let outer_ring = sdf_cov((r - 109.0).abs() - 8.0);
        let fill = sdf_cov(r - 101.0) * 0.16;
        let inner_ring = sdf_cov((r - 64.0).abs() - 2.2) * 0.32;
        let center_dot = sdf_cov(r - 10.0) * 0.60;

        let white_a = outer_ring.max(fill).max(inner_ring).max(center_dot);
        if white_a > 0.0 || outer_shadow > 0.0 {
            let out_a = white_a + outer_shadow * (1.0 - white_a);
            if out_a <= 1e-5 {
                return Color::rgba(0.0, 0.0, 0.0, 0.0);
            }
            let lum = white_a / out_a;
            Color::rgba(lum, lum, lum, out_a)
        } else {
            Color::rgba(0.0, 0.0, 0.0, 0.0)
        }
    })
}

/// Expanding tracking ring around slider ball (512x512 @2x = 256x256 @1x).
fn gen_sliderfollowcircle() -> RgbaImage {
    let size = 512;
    let c = 256.0f32;
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        let outer_ring = sdf_cov((r - 230.0).abs() - 6.5);
        let outer_glow = (-((r - 230.0).abs().max(6.5) - 6.5).powi(2) / 140.0).exp() * 0.25;
        let inner_ring = sdf_cov((r - 208.0).abs() - 2.0) * 0.35;
        let interior = sdf_cov(r - 224.0) * (0.04 + 0.08 * (r / 224.0).powi(2));

        let a = outer_ring.max(outer_glow).max(inner_ring).max(interior);
        if a <= 0.002 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }
        // Pure white core ring with very faint ice-blue tint on glow
        let tint = if outer_ring > 0.5 { 0.0 } else { 0.12 };
        Color::rgba(1.0 - tint * 0.4, 1.0 - tint * 0.05, 1.0, a)
    })
}

/// Small bright slider tick dot (32x32 @2x = 16x16 @1x).
fn gen_sliderscorepoint() -> RgbaImage {
    let size = 32;
    let c = 16.0f32;
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        let dot = sdf_cov(r - 7.0);
        let rim = sdf_cov(r - 10.5) * 0.55;
        let out_a = dot + rim * (1.0 - dot);
        if out_a <= 1e-5 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }
        let lum = (dot + 0.05 * rim * (1.0 - dot)) / out_a;
        Color::rgba(lum, lum, lum, out_a)
    })
}

/// Slider reverse arrow pointing right (+X) centered in 256x256 @2x.
fn gen_reversearrow() -> RgbaImage {
    let size = 256;
    let c = 128.0f32;
    fill_pixels(size, size, |x, y| {
        let px = x - c;
        let py = y - c;
        // Shaft + two chevron wings pointing right
        let d_shaft = sdf_segment(px, py, -42.0, 0.0, 34.0, 0.0) - 9.5;
        let d_top = sdf_segment(px, py, 4.0, -34.0, 38.0, 0.0) - 9.5;
        let d_bot = sdf_segment(px, py, 4.0, 34.0, 38.0, 0.0) - 9.5;
        let d = d_shaft.min(d_top).min(d_bot);

        let fill = sdf_cov(d);
        let outline = sdf_cov(d - 4.0) * 0.55;
        let out_a = fill + outline * (1.0 - fill);
        if out_a <= 1e-5 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }
        let lum = (fill + 0.04 * outline * (1.0 - fill)) / out_a;
        Color::rgba(lum, lum, lum, out_a)
    })
}

/// Subtle glowing followpoint dot (32x32 @2x = 16x16 @1x).
fn gen_followpoint() -> RgbaImage {
    let size = 32;
    let c = 16.0f32;
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        let core = sdf_cov(r - 5.2);
        let halo = (-(r * r) / 38.0).exp() * 0.45;
        let a = core.max(halo);
        Color::rgba(0.95, 0.98, 1.0, a)
    })
}

/// Crisp modern gameplay cursor (128x128 @2x = 64x64 @1x).
fn gen_cursor() -> RgbaImage {
    let size = 128;
    let c = 64.0f32;
    let cyan = Color::rgb_u8(56, 218, 255);
    let white = Color::rgba(1.0, 1.0, 1.0, 1.0);
    let dark = Color::rgba(0.04, 0.08, 0.14, 0.72);

    let mut img = RgbaImage::new(size, size);
    for y in 0..size {
        let fy = y as f32 + 0.5;
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let r = (fx - c).hypot(fy - c);

            // Outer soft neon glow
            let glow_a = (-((r - 32.0).max(0.0)).powi(2) / 165.0).exp() * 0.52;
            if glow_a > 0.002 && r < 62.0 {
                let edge_fade = smoothstep(62.0, 48.0, r);
                blend_over(&mut img, x, y, cyan.with_alpha(glow_a * edge_fade));
            }

            // Translucent dark inner bed so cursor reads on bright circles
            let bed_a = sdf_cov(r - 36.0) * 0.45;
            if bed_a > 0.002 {
                blend_over(&mut img, x, y, dark.with_alpha(bed_a));
            }

            // Outer bright cyan ring with white inner edge
            let ring_a = sdf_cov((r - 31.5).abs() - 5.2);
            if ring_a > 0.002 {
                let t = ((r - 26.3) / 10.4).clamp(0.0, 1.0);
                let ring_col = white.lerp(cyan, smoothstep(0.0, 0.65, t));
                blend_over(&mut img, x, y, ring_col.with_alpha(ring_a));
            }

            // Crisp pinpoint white center
            let center_a = sdf_cov(r - 9.5);
            if center_a > 0.002 {
                blend_over(&mut img, x, y, white.with_alpha(center_a));
            }
        }
    }
    img
}

/// Soft luminous cursor trail orb (96x96 @2x = 48x48 @1x).
fn gen_cursortrail() -> RgbaImage {
    let size = 96;
    let c = 48.0f32;
    let cyan = Color::rgb_u8(56, 218, 255);
    let core = Color::rgb_u8(216, 248, 255);
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        let u = (r / 44.0).clamp(0.0, 1.0);
        let falloff = (1.0 - u).powf(2.4);
        let col = core.lerp(cyan, smoothstep(0.0, 0.55, u));
        col.with_alpha(falloff * 0.62)
    })
}

/// Additive hit flash lighting (256x256 @2x = 128x128 @1x, pure white for tinting).
fn gen_lighting() -> RgbaImage {
    let size = 256;
    let c = 128.0f32;
    fill_pixels(size, size, |x, y| {
        let dx = x - c;
        let dy = y - c;
        let r = dx.hypot(dy);
        let u = (r / 124.0).clamp(0.0, 1.0);
        let radial = (1.0 - u).powf(2.4) * 0.72;
        // Subtle 4-point star flare
        let ax = (-dy.abs() / 11.0).exp() * (1.0 - (dx.abs() / 120.0).min(1.0)).powf(1.8);
        let ay = (-dx.abs() / 11.0).exp() * (1.0 - (dy.abs() / 120.0).min(1.0)).powf(1.8);
        let flare = (ax + ay) * 0.28;
        Color::rgba(1.0, 1.0, 1.0, (radial + flare).min(1.0))
    })
}

/// Stylized red X miss judgment (192x192 @2x = 96x96 @1x).
fn gen_hit0() -> RgbaImage {
    let size = 192;
    let c = 96.0f32;
    let arm = 42.0f32;
    let half_w = 11.5f32;
    let top_col = Color::rgb_u8(255, 134, 150);
    let bot_col = Color::rgb_u8(224, 30, 62);
    let glow_col = Color::rgb_u8(255, 48, 76);

    fill_pixels(size, size, |x, y| {
        let px = x - c;
        let py = y - c;
        let d1 = sdf_segment(px, py, -arm, -arm, arm, arm) - half_w;
        let d2 = sdf_segment(px, py, -arm, arm, arm, -arm) - half_w;
        let d = d1.min(d2);

        let mut col = Color::rgba(0.0, 0.0, 0.0, 0.0);
        let glow_a = (-(d.max(0.0).powi(2)) / 260.0).exp() * 0.45;
        if glow_a > 0.002 {
            col = glow_col.with_alpha(glow_a);
        }
        let stroke_a = sdf_cov(d - 4.5) * 0.88;
        if stroke_a > 0.002 {
            let stroke = Color::rgba(0.08, 0.02, 0.04, stroke_a);
            let out_a = stroke.a + col.a * (1.0 - stroke.a);
            col = Color::rgba(
                (stroke.r * stroke.a + col.r * col.a * (1.0 - stroke.a)) / out_a,
                (stroke.g * stroke.a + col.g * col.a * (1.0 - stroke.a)) / out_a,
                (stroke.b * stroke.a + col.b * col.a * (1.0 - stroke.a)) / out_a,
                out_a,
            );
        }
        let fill_a = sdf_cov(d);
        if fill_a > 0.002 {
            let t = ((py + arm + half_w) / (2.0 * (arm + half_w))).clamp(0.0, 1.0);
            let fill = top_col.lerp(bot_col, t).with_alpha(fill_a);
            let out_a = fill.a + col.a * (1.0 - fill.a);
            col = Color::rgba(
                (fill.r * fill.a + col.r * col.a * (1.0 - fill.a)) / out_a,
                (fill.g * fill.a + col.g * col.a * (1.0 - fill.a)) / out_a,
                (fill.b * fill.a + col.b * col.a * (1.0 - fill.a)) / out_a,
                out_a,
            );
        }
        col
    })
}

/// Numeric hit judgment (`50`, `100`, `100k`, `300`, `300k`, `300g`) at 256x192 @2x.
fn gen_hit_judgment(
    font: &FontRef<'_>,
    label: &str,
    scale: f32,
    top: Color,
    bot: Color,
    glow: Color,
    burst: bool,
) -> RgbaImage {
    let w = 256;
    let h = 192;
    let mut img = RgbaImage::new(w, h);

    if burst {
        // Subtle celebratory starburst behind katu / geki judgments
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        for y in 0..h {
            let dy = y as f32 + 0.5 - cy;
            for x in 0..w {
                let dx = x as f32 + 0.5 - cx;
                let r = dx.hypot(dy);
                let ang = dy.atan2(dx);
                let rays = (ang * 8.0).cos().abs().powf(4.0);
                let rad = (1.0 - (r / 92.0).min(1.0)).powf(1.8);
                let a = (rad * (0.28 + 0.45 * rays)) * glow.a;
                if a > 0.004 {
                    blend_over(&mut img, x, y, glow.with_alpha(a));
                }
            }
        }
    }

    draw_styled_text(
        &mut img,
        font,
        label,
        &TextStyle {
            scale,
            top_color: top,
            bottom_color: bot,
            stroke_width: 4.5,
            stroke_color: Color::rgba(0.05, 0.07, 0.12, 0.90),
            glow_sigma: 8.0,
            glow_color: glow,
            shadow_offset: (0.0, 4.0),
            shadow_sigma: 4.5,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.50),
            fixed_baseline_y: None,
            letter_spacing: -2.0,
        },
    );
    img
}

/// Modern spinner base layer (768x768 @2x = 384x384 @1x).
fn gen_spinner_bottom() -> RgbaImage {
    let size = 768;
    let c = 384.0f32;
    fill_pixels(size, size, |x, y| {
        let dx = x - c;
        let dy = y - c;
        let r = dx.hypot(dy);
        if r > 356.0 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }

        // Translucent dark slate disc
        let disc_a = sdf_cov(r - 344.0) * 0.72;
        let u = (r / 344.0).clamp(0.0, 1.0);
        let mut col = Color::rgba(0.05 + 0.04 * u, 0.07 + 0.05 * u, 0.12 + 0.06 * u, disc_a);

        // Subtle concentric guide rings
        let r1 = sdf_cov((r - 245.0).abs() - 1.4) * 0.16;
        let r2 = sdf_cov((r - 155.0).abs() - 1.2) * 0.14;
        let outer_rim = sdf_cov((r - 340.0).abs() - 3.6) * 0.78;

        // 24 precision dial tick marks around the perimeter
        let ang = dy.atan2(dx).rem_euclid(TAU);
        let step = TAU / 24.0;
        let nearest = ((ang / step).round() * step - ang).abs();
        let arc_dist = nearest * r;
        let tick_a = if (294.0..=322.0).contains(&r) {
            let radial_fade = sdf_cov((r - 308.0).abs() - 12.0);
            sdf_cov(arc_dist - 2.2) * radial_fade * 0.28
        } else {
            0.0
        };

        let hi_a = outer_rim.max(r1).max(r2).max(tick_a);
        if hi_a > 0.002 {
            let hi = Color::rgb_u8(178, 226, 255).with_alpha(hi_a);
            let out_a = hi.a + col.a * (1.0 - hi.a);
            if out_a > 1e-5 {
                col = Color::rgba(
                    (hi.r * hi.a + col.r * col.a * (1.0 - hi.a)) / out_a,
                    (hi.g * hi.a + col.g * col.a * (1.0 - hi.a)) / out_a,
                    (hi.b * hi.a + col.b * col.a * (1.0 - hi.a)) / out_a,
                    out_a,
                );
            }
        }
        col
    })
}

/// Modern spinner rotating top layer (768x768 @2x = 384x384 @1x).
fn gen_spinner_top() -> RgbaImage {
    let size = 768;
    let c = 384.0f32;
    let cyan = Color::rgb_u8(72, 214, 255);
    let white = Color::rgba(1.0, 1.0, 1.0, 1.0);

    fill_pixels(size, size, |x, y| {
        let dx = x - c;
        let dy = y - c;
        let r = dx.hypot(dy);
        if !(96.0..=342.0).contains(&r) {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }

        // 6 sleek curved turbine arcs + 3 bright outer segmented arcs
        let ang = dy.atan2(dx);
        let twist = (r - 120.0) * 0.0032;
        let sector = ((ang - twist).rem_euclid(TAU / 6.0)) / (TAU / 6.0); // 0..1

        // Swept blade shape inside r = 115..305
        let radial_env = smoothstep(115.0, 145.0, r) * smoothstep(308.0, 285.0, r);
        let blade = smoothstep(0.06, 0.14, sector) * smoothstep(0.42, 0.30, sector) * radial_env;

        // 3 crisp bright cyan outer arc bars around r = 316..328
        let outer_sector = ang.rem_euclid(TAU / 3.0) / (TAU / 3.0);
        let arc_rad = sdf_cov((r - 322.0).abs() - 5.5);
        let arc_ang = smoothstep(0.08, 0.12, outer_sector) * smoothstep(0.62, 0.58, outer_sector);
        let outer_arc = arc_rad * arc_ang;

        let mut col = Color::rgba(0.0, 0.0, 0.0, 0.0);
        if blade > 0.002 {
            let t = ((r - 120.0) / 185.0).clamp(0.0, 1.0);
            col = white.lerp(cyan, t * 0.65).with_alpha(blade * 0.44);
        }
        if outer_arc > 0.002 {
            let bar = white.lerp(cyan, 0.45).with_alpha(outer_arc * 0.92);
            let out_a = bar.a + col.a * (1.0 - bar.a);
            if out_a > 1e-5 {
                col = Color::rgba(
                    (bar.r * bar.a + col.r * col.a * (1.0 - bar.a)) / out_a,
                    (bar.g * bar.a + col.g * col.a * (1.0 - bar.a)) / out_a,
                    (bar.b * bar.a + col.b * col.a * (1.0 - bar.a)) / out_a,
                    out_a,
                );
            }
        }
        col
    })
}

/// Modern spinner center hub (768x768 @2x).
fn gen_spinner_middle() -> RgbaImage {
    let size = 768;
    let c = 384.0f32;
    let cyan = Color::rgb_u8(84, 218, 255);
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        if r > 104.0 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }
        let body = sdf_cov(r - 78.0) * 0.88;
        let ring = sdf_cov((r - 80.0).abs() - 6.0);
        let glow = (-((r - 80.0).max(0.0)).powi(2) / 140.0).exp() * 0.32;

        let mut col = Color::rgba(0.07, 0.10, 0.16, body);
        if glow > 0.002 {
            let g = cyan.with_alpha(glow);
            let out_a = g.a + col.a * (1.0 - g.a);
            if out_a > 1e-5 {
                col = Color::rgba(
                    (g.r * g.a + col.r * col.a * (1.0 - g.a)) / out_a,
                    (g.g * g.a + col.g * col.a * (1.0 - g.a)) / out_a,
                    (g.b * g.a + col.b * col.a * (1.0 - g.a)) / out_a,
                    out_a,
                );
            }
        }
        if ring > 0.002 {
            let rcol = Color::rgba(1.0, 1.0, 1.0, ring);
            let out_a = rcol.a + col.a * (1.0 - rcol.a);
            col = Color::rgba(
                (rcol.r * rcol.a + col.r * col.a * (1.0 - rcol.a)) / out_a,
                (rcol.g * rcol.a + col.g * col.a * (1.0 - rcol.a)) / out_a,
                (rcol.b * rcol.a + col.b * col.a * (1.0 - rcol.a)) / out_a,
                out_a,
            );
        }
        col
    })
}

/// Modern spinner inner core cap (768x768 @2x).
fn gen_spinner_middle2() -> RgbaImage {
    let size = 768;
    let c = 384.0f32;
    let cyan = Color::rgb_u8(72, 218, 255);
    fill_pixels(size, size, |x, y| {
        let dx = x - c;
        let dy = y - c;
        let r = dx.hypot(dy);
        if r > 46.0 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }
        let ring = sdf_cov((r - 30.0).abs() - 4.0);
        let core = sdf_cov(r - 13.0);
        let mut col = cyan.with_alpha(ring * 0.92);
        if core > 0.002 {
            let out_a = core + col.a * (1.0 - core);
            col = Color::rgba(
                (core + col.r * col.a * (1.0 - core)) / out_a,
                (core + col.g * col.a * (1.0 - core)) / out_a,
                (core + col.b * col.a * (1.0 - core)) / out_a,
                out_a,
            );
        }
        col
    })
}

/// Modern spinner outer luminous progress glow (768x768 @2x).
fn gen_spinner_glow() -> RgbaImage {
    let size = 768;
    let c = 384.0f32;
    let cyan = Color::rgb_u8(64, 214, 255);
    let white = Color::rgb_u8(216, 248, 255);
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        if r > 382.0 || r < 220.0 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }
        let d = (r - 338.0).abs();
        let a = (-(d * d) / 680.0).exp() * 0.72 * smoothstep(382.0, 362.0, r);
        let col = white.lerp(cyan, (d / 48.0).clamp(0.0, 1.0));
        col.with_alpha(a)
    })
}

/// Spinner shrinking approach ring (768x768 @2x = 384x384 @1x).
fn gen_spinner_approachcircle() -> RgbaImage {
    let size = 768;
    let c = 384.0f32;
    fill_pixels(size, size, |x, y| {
        let r = (x - c).hypot(y - c);
        let d = (r - 368.0).abs() - 4.5;
        let core = sdf_cov(d);
        let glow = (-(d.max(0.0).powi(2)) / 24.0).exp() * 0.28;
        Color::rgba(1.0, 1.0, 1.0, core.max(glow))
    })
}

/// Spinner RPM HUD plaque (384x112 @2x = 192x56 @1x).
fn gen_spinner_rpm(font: &FontRef<'_>) -> RgbaImage {
    let w = 384;
    let h = 112;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;

    let mut img = fill_pixels(w, h, |x, y| {
        let d = sdf_rounded_box(x - cx, y - cy, cx - 8.0, cy - 8.0, 26.0);
        let bg = sdf_cov(d) * 0.80;
        let border = sdf_cov((d + 1.5).abs() - 2.0) * 0.65;
        let mut col = Color::rgba(0.06, 0.09, 0.15, bg);
        if border > 0.002 {
            let b = Color::rgb_u8(120, 214, 255).with_alpha(border);
            let out_a = b.a + col.a * (1.0 - b.a);
            col = Color::rgba(
                (b.r * b.a + col.r * col.a * (1.0 - b.a)) / out_a,
                (b.g * b.a + col.g * col.a * (1.0 - b.a)) / out_a,
                (b.b * b.a + col.b * col.a * (1.0 - b.a)) / out_a,
                out_a,
            );
        }
        col
    });

    draw_text_left(
        &mut img,
        font,
        "RPM",
        46.0,
        32.0,
        72.0,
        Color::rgb_u8(168, 226, 255),
    );
    img
}

/// Spinner "CLEAR!" and "SPIN!" banners.
fn gen_spinner_banner(
    font: &FontRef<'_>,
    w: u32,
    h: u32,
    label: &str,
    top: Color,
    bot: Color,
    glow: Color,
) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    draw_styled_text(
        &mut img,
        font,
        label,
        &TextStyle {
            scale: 118.0,
            top_color: top,
            bottom_color: bot,
            stroke_width: 4.5,
            stroke_color: Color::rgba(0.04, 0.07, 0.12, 0.90),
            glow_sigma: 10.0,
            glow_color: glow,
            shadow_offset: (0.0, 4.0),
            shadow_sigma: 4.0,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.45),
            fixed_baseline_y: None,
            letter_spacing: 4.0,
        },
    );
    img
}

/// Hit circle digits `default-0`..`default-9` (84x112 @2x = 42x56 @1x).
fn gen_circle_digit(font: &FontRef<'_>, text: &str) -> RgbaImage {
    let mut img = RgbaImage::new(84, 112);
    draw_styled_text(
        &mut img,
        font,
        text,
        &TextStyle {
            scale: 92.0,
            top_color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            bottom_color: Color::rgb_u8(236, 244, 255),
            stroke_width: 3.2,
            stroke_color: Color::rgba(0.04, 0.06, 0.10, 0.85),
            glow_sigma: 0.0,
            glow_color: Color::rgba(0.0, 0.0, 0.0, 0.0),
            shadow_offset: (0.0, 3.0),
            shadow_sigma: 3.0,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.48),
            fixed_baseline_y: Some(86.0),
            letter_spacing: 0.0,
        },
    );
    img
}

/// Score & combo HUD glyphs (`score-0`..`9`, comma, dot, percent, x).
fn gen_score_glyph(font: &FontRef<'_>, w: u32, h: u32, text: &str, scale: f32) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    draw_styled_text(
        &mut img,
        font,
        text,
        &TextStyle {
            scale,
            top_color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            bottom_color: Color::rgb_u8(220, 236, 255),
            stroke_width: 2.2,
            stroke_color: Color::rgba(0.04, 0.06, 0.11, 0.82),
            glow_sigma: 0.0,
            glow_color: Color::rgba(0.0, 0.0, 0.0, 0.0),
            shadow_offset: (0.0, 2.5),
            shadow_sigma: 2.5,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.45),
            fixed_baseline_y: Some(66.0),
            letter_spacing: 0.0,
        },
    );
    img
}

/// HP bar container (`scorebar-bg`, 684x52 @2x = 342x26 @1x).
/// Bar track slot aligns with osu! v2 `scorebar-colour` placement at (7.5, 7.8) @1x = (15, 15.6) @2x.
fn gen_scorebar_bg() -> RgbaImage {
    let w = 684;
    let h = 52;
    fill_pixels(w, h, |x, y| {
        // Outer sleek rounded HUD capsule centered around y = 25.5
        let body_d = sdf_rounded_box(x - 340.0, y - 25.5, 334.0, 20.5, 14.0);
        let body_a = sdf_cov(body_d) * 0.86;
        let border_a = sdf_cov((body_d + 1.2).abs() - 1.7) * 0.62;

        // Recessed inner bar track: x = 14..660, y = 14.5..36.5 (646x22 slot for 644x20 fill at (15, 15.6))
        let track_d = sdf_rounded_box(x - 337.0, y - 25.5, 323.5, 11.2, 8.0);
        let track_a = sdf_cov(track_d);

        let mut col = Color::rgba(0.06, 0.08, 0.14, body_a);
        if track_a > 0.002 {
            let tcol = Color::rgba(0.02, 0.03, 0.06, 0.92 * track_a);
            let out_a = tcol.a + col.a * (1.0 - tcol.a);
            if out_a > 1e-5 {
                col = Color::rgba(
                    (tcol.r * tcol.a + col.r * col.a * (1.0 - tcol.a)) / out_a,
                    (tcol.g * tcol.a + col.g * col.a * (1.0 - tcol.a)) / out_a,
                    (tcol.b * tcol.a + col.b * col.a * (1.0 - tcol.a)) / out_a,
                    out_a,
                );
            }
        }
        if border_a > 0.002 {
            let b = Color::rgb_u8(168, 214, 255).with_alpha(border_a);
            let out_a = b.a + col.a * (1.0 - b.a);
            col = Color::rgba(
                (b.r * b.a + col.r * col.a * (1.0 - b.a)) / out_a,
                (b.g * b.a + col.g * col.a * (1.0 - b.a)) / out_a,
                (b.b * b.a + col.b * col.a * (1.0 - b.a)) / out_a,
                out_a,
            );
        }
        col
    })
}

/// Active HP fill bar (`scorebar-colour`, 644x20 @2x = 322x10 @1x).
fn gen_scorebar_colour() -> RgbaImage {
    let w = 644;
    let h = 20;
    let left_col = Color::rgb_u8(52, 168, 255);
    let mid_col = Color::rgb_u8(56, 224, 245);
    let right_col = Color::rgb_u8(168, 255, 242);

    fill_pixels(w, h, |x, y| {
        let d = sdf_rounded_box(x - 322.0, y - 10.0, 321.0, 9.0, 7.0);
        let a = sdf_cov(d);
        if a <= 0.002 {
            return Color::rgba(0.0, 0.0, 0.0, 0.0);
        }
        let ux = (x / w as f32).clamp(0.0, 1.0);
        let mut col = if ux < 0.6 {
            left_col.lerp(mid_col, ux / 0.6)
        } else {
            mid_col.lerp(right_col, (ux - 0.6) / 0.4)
        };
        // Subtle glossy top highlight
        let uy = (y / h as f32).clamp(0.0, 1.0);
        let sheen = smoothstep(0.55, 0.08, uy) * 0.28;
        col = col.lerp(Color::rgba(1.0, 1.0, 1.0, 1.0), sheen);
        col.with_alpha(a)
    })
}

/// Input overlay key button (`inputoverlay-key`, 88x88 @2x = 44x44 @1x).
/// Light neutral fill so renderer keypress tinting works cleanly.
fn gen_inputoverlay_key() -> RgbaImage {
    let size = 88;
    let c = 44.0f32;
    fill_pixels(size, size, |x, y| {
        let d = sdf_rounded_box(x - c, y - c, 37.0, 37.0, 13.0);
        let fill_a = sdf_cov(d);
        if fill_a <= 0.002 {
            let shadow = (-(d.max(0.0).powi(2)) / 14.0).exp() * 0.35;
            return Color::rgba(0.02, 0.04, 0.08, shadow);
        }
        let uy = (y / size as f32).clamp(0.0, 1.0);
        let top = Color::rgb_u8(248, 250, 255);
        let bot = Color::rgb_u8(216, 224, 238);
        let mut col = top.lerp(bot, uy);
        let rim = sdf_cov((d + 2.0).abs() - 1.6);
        if rim > 0.0 {
            col = col.lerp(Color::rgba(1.0, 1.0, 1.0, 1.0), rim * 0.65);
        }
        col.with_alpha(fill_a * 0.94)
    })
}

/// Input overlay background panel (`inputoverlay-background`, 386x110 @2x = 193x55 @1x).
/// Authored horizontally per osu!stable spec (rotated 90 deg CW on screen).
fn gen_inputoverlay_background() -> RgbaImage {
    let w = 386;
    let h = 110;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    fill_pixels(w, h, |x, y| {
        let d = sdf_rounded_box(x - cx, y - cy, cx - 6.0, cy - 6.0, 18.0);
        let bg_a = sdf_cov(d) * 0.76;
        let border_a = sdf_cov((d + 1.5).abs() - 1.8) * 0.45;
        let mut col = Color::rgba(0.06, 0.08, 0.14, bg_a);
        if border_a > 0.002 {
            let b = Color::rgb_u8(168, 212, 255).with_alpha(border_a);
            let out_a = b.a + col.a * (1.0 - b.a);
            col = Color::rgba(
                (b.r * b.a + col.r * col.a * (1.0 - b.a)) / out_a,
                (b.g * b.a + col.g * col.a * (1.0 - b.a)) / out_a,
                (b.b * b.a + col.b * col.a * (1.0 - b.a)) / out_a,
                out_a,
            );
        }
        col
    })
}

/// Modern hexagonal mod badge (`selection-mod-*`, 140x140 @2x = 70x70 @1x).
fn gen_mod_icon(bold: &FontRef<'_>, code: &str, top: Color, bot: Color) -> RgbaImage {
    let size = 140;
    let c = 70.0f32;
    // Slightly rotated sleek rounded hexagon medallion
    let rot = PI / 12.0; // subtle 15-degree tilt for iconic osu! mod flair
    let (sin_r, cos_r) = rot.sin_cos();

    let mut img = fill_pixels(size, size, |x, y| {
        let dx = x - c;
        let dy = y - c;
        let rx = dx * cos_r - dy * sin_r;
        let ry = dx * sin_r + dy * cos_r;
        // Rounded hexagon (shrink radius then subtract corner rounding)
        let d = sdf_hexagon(rx, ry, 46.0) - 10.0;

        let shadow_d = sdf_hexagon(rx, ry - 4.0, 46.0) - 10.0;
        let shadow_a = (-(shadow_d.max(0.0).powi(2)) / 65.0).exp() * 0.48;

        let body_a = sdf_cov(d);
        let mut col = Color::rgba(0.02, 0.03, 0.07, shadow_a);

        if body_a > 0.002 {
            let uy = ((dy + 56.0) / 112.0).clamp(0.0, 1.0);
            let mut fill = top.lerp(bot, uy);
            // Glossy diagonal sheen across top half
            let sheen = smoothstep(0.45, -0.15, uy + (dx / 180.0)) * 0.24;
            fill = fill.lerp(Color::rgba(1.0, 1.0, 1.0, 1.0), sheen);

            // Crisp bright inner highlight rim
            let inner_rim = sdf_cov((d + 4.5).abs() - 1.8) * 0.65;
            fill = fill.lerp(Color::rgba(1.0, 1.0, 1.0, 1.0), inner_rim);

            // Outer dark contour for crisp separation
            let edge_dark = sdf_cov((d + 0.8).abs() - 1.2) * 0.35;
            fill = fill.lerp(Color::rgba(0.04, 0.05, 0.09, 1.0), edge_dark);

            let out_a = body_a + col.a * (1.0 - body_a);
            col = Color::rgba(
                (fill.r * body_a + col.r * col.a * (1.0 - body_a)) / out_a,
                (fill.g * body_a + col.g * col.a * (1.0 - body_a)) / out_a,
                (fill.b * body_a + col.b * col.a * (1.0 - body_a)) / out_a,
                out_a,
            );
        }
        col
    });

    draw_styled_text(
        &mut img,
        bold,
        code,
        &TextStyle {
            scale: 56.0,
            top_color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            bottom_color: Color::rgb_u8(236, 244, 255),
            stroke_width: 2.6,
            stroke_color: Color::rgba(0.04, 0.06, 0.12, 0.72),
            glow_sigma: 0.0,
            glow_color: Color::rgba(0.0, 0.0, 0.0, 0.0),
            shadow_offset: (0.0, 3.0),
            shadow_sigma: 3.0,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.45),
            fixed_baseline_y: None,
            letter_spacing: -1.0,
        },
    );
    img
}

/// Ranking grade letter (`ranking-xh`..`ranking-d` and `-small` variants).
fn gen_grade(
    font: &FontRef<'_>,
    (w, h): (u32, u32),
    glyph: &str,
    top: Color,
    bot: Color,
    glow: Color,
    small: bool,
) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    let is_double = glyph.len() > 1;
    let scale = match (small, is_double) {
        (false, false) => 206.0,
        (false, true) => 152.0,
        (true, false) => 68.0,
        (true, true) => 50.0,
    };
    draw_styled_text(
        &mut img,
        font,
        glyph,
        &TextStyle {
            scale,
            top_color: top,
            bottom_color: bot,
            stroke_width: if small { 2.2 } else { 5.0 },
            stroke_color: Color::rgba(0.05, 0.07, 0.12, 0.90),
            glow_sigma: if small { 3.5 } else { 11.0 },
            glow_color: glow,
            shadow_offset: if small { (0.0, 2.0) } else { (0.0, 6.0) },
            shadow_sigma: if small { 2.5 } else { 6.0 },
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.50),
            fixed_baseline_y: None,
            letter_spacing: if is_double {
                if small { -3.0 } else { -8.0 }
            } else {
                0.0
            },
        },
    );
    img
}
