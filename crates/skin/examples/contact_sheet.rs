//! Render a labelled contact sheet of every texture in a skin.
//!
//! Usage:
//!   cargo run -p osu-skin --example contact_sheet -- out.png
//!   cargo run -p osu-skin --example contact_sheet -- path/to/skin.osk out.png

use std::env;
use std::path::PathBuf;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use anyhow::{Context, Result, bail};
use image::{Rgba, RgbaImage, imageops};
use osu_skin::{Skin, Texture, fonts};

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let (skin, out_path): (Skin, PathBuf) = match args.as_slice() {
        [out] => (Skin::builtin(), PathBuf::from(out)),
        [skin_path, out] => (
            Skin::load(&PathBuf::from(skin_path))
                .with_context(|| format!("failed to load skin: {skin_path}"))?,
            PathBuf::from(out),
        ),
        _ => bail!("usage: contact_sheet [skin.osk|skin_dir] out.png"),
    };

    let sheet = build_contact_sheet(&skin);
    sheet
        .save(&out_path)
        .with_context(|| format!("failed to save contact sheet to {}", out_path.display()))?;
    println!(
        "Wrote contact sheet ({}x{}, {} textures, {} sounds) to {}",
        sheet.width(),
        sheet.height(),
        skin.textures.len(),
        skin.sounds.len(),
        out_path.display()
    );
    Ok(())
}

fn build_contact_sheet(skin: &Skin) -> RgbaImage {
    let bold = FontRef::try_from_slice(fonts::BOLD).expect("valid Exo2-Bold");
    let regular = FontRef::try_from_slice(fonts::REGULAR).expect("valid Exo2-Regular");

    let mut items: Vec<(&String, &Texture)> = skin.textures.iter().collect();
    items.sort_by(|a, b| a.0.cmp(b.0));

    let cols = 8u32;
    let cell_w = 220u32;
    let cell_h = 216u32;
    let pad = 16u32;
    let header_h = 110u32;
    let preview_h = 250u32;

    let rows = (items.len() as u32).div_ceil(cols).max(1);
    let sheet_w = pad + cols * (cell_w + pad);
    let sheet_h = header_h + preview_h + pad + rows * (cell_h + pad) + pad;

    let mut img = RgbaImage::from_pixel(sheet_w, sheet_h, Rgba([18, 22, 33, 255]));

    // Header
    let title = if skin.ini.name.is_empty() {
        "Unnamed Skin".to_string()
    } else {
        skin.ini.name.clone()
    };
    let subtitle = format!(
        "Author: {}   |   Version: {:.1}   |   Textures: {}   |   Sounds: {}",
        if skin.ini.author.is_empty() {
            "-"
        } else {
            &skin.ini.author
        },
        skin.ini.version,
        skin.textures.len(),
        skin.sounds.len()
    );
    draw_text(
        &mut img,
        &bold,
        &title,
        36.0,
        24.0,
        48.0,
        [242, 247, 255, 255],
    );
    draw_text(
        &mut img,
        &regular,
        &subtitle,
        20.0,
        24.0,
        80.0,
        [160, 178, 204, 255],
    );

    // Combo colour swatches in header right
    let swatch_r = 16i32;
    let base_x = sheet_w as i32 - 36 - (skin.ini.combo_colors.len() as i32) * 44;
    draw_text(
        &mut img,
        &regular,
        "Combo colours:",
        18.0,
        (base_x - 145).max(520) as f32,
        62.0,
        [160, 178, 204, 255],
    );
    for (idx, &[r, g, b]) in skin.ini.combo_colors.iter().enumerate() {
        let cx = base_x + idx as i32 * 44 + 20;
        let cy = 56;
        draw_disc(&mut img, cx, cy, swatch_r, [r, g, b, 255]);
    }

    // Composited Gameplay Preview Strip
    let prev_x = pad;
    let prev_y = header_h;
    let prev_w = sheet_w - 2 * pad;
    fill_rect(
        &mut img,
        prev_x,
        prev_y,
        prev_w,
        preview_h,
        [12, 15, 23, 255],
    );
    draw_border(
        &mut img,
        prev_x,
        prev_y,
        prev_w,
        preview_h,
        [46, 58, 82, 255],
    );
    draw_text(
        &mut img,
        &bold,
        "Composited Preview (Circles + Approach, Spinner Layers, HP Bar, Cursor)",
        18.0,
        (prev_x + 14) as f32,
        (prev_y + 26) as f32,
        [176, 206, 240, 255],
    );
    draw_composited_preview(&mut img, skin, prev_x, prev_y + 34, prev_w, preview_h - 40);

    // Individual texture grid
    let grid_y0 = header_h + preview_h + pad;
    for (idx, (name, tex)) in items.iter().enumerate() {
        let col = idx as u32 % cols;
        let row = idx as u32 / cols;
        let x0 = pad + col * (cell_w + pad);
        let y0 = grid_y0 + row * (cell_h + pad);

        // Card background
        fill_rect(&mut img, x0, y0, cell_w, cell_h, [25, 31, 46, 255]);
        draw_border(&mut img, x0, y0, cell_w, cell_h, [46, 56, 78, 255]);

        // Checkerboard preview area
        let box_x = x0 + 8;
        let box_y = y0 + 8;
        let box_w = cell_w - 16;
        let box_h = cell_h - 56;
        draw_checkerboard(&mut img, box_x, box_y, box_w, box_h);

        // Scale texture preserving aspect ratio into box (don't upscale beyond 2x)
        let max_w = (box_w - 12) as f32;
        let max_h = (box_h - 12) as f32;
        let tw = tex.width().max(1) as f32;
        let th = tex.height().max(1) as f32;
        let fit = (max_w / tw).min(max_h / th).min(2.0);
        let dw = (tw * fit).round().max(1.0) as u32;
        let dh = (th * fit).round().max(1.0) as u32;
        let resized = if dw == tex.width() && dh == tex.height() {
            (*tex.image).clone()
        } else {
            imageops::resize(&*tex.image, dw, dh, imageops::FilterType::Lanczos3)
        };
        let dx = box_x + (box_w - dw) / 2;
        let dy = box_y + (box_h - dh) / 2;
        blit_over(&mut img, &resized, dx as i32, dy as i32, [255, 255, 255]);

        // Label + metrics
        draw_text(
            &mut img,
            &bold,
            name,
            15.5,
            (x0 + 8) as f32,
            (y0 + cell_h - 26) as f32,
            [236, 242, 255, 255],
        );
        let info = format!("{}x{} @{:.0}x", tex.width(), tex.height(), tex.scale);
        draw_text(
            &mut img,
            &regular,
            &info,
            13.5,
            (x0 + 8) as f32,
            (y0 + cell_h - 9) as f32,
            [138, 156, 186, 255],
        );
    }

    img
}

fn draw_composited_preview(dst: &mut RgbaImage, skin: &Skin, x0: u32, y0: u32, w: u32, h: u32) {
    let cy = y0 as i32 + (h as i32) / 2;
    let colors = skin.combo_colors();

    // 1. Four tinted hitcircles with numbers & approach circle on the first
    for i in 0..4 {
        let tint = colors[i % colors.len().max(1)];
        let cx = x0 as i32 + 95 + i as i32 * 135;
        let circle_px = 116u32;
        if let Some(hc) = skin.texture("hitcircle") {
            let r = imageops::resize(
                &*hc.image,
                circle_px,
                circle_px,
                imageops::FilterType::Lanczos3,
            );
            blit_over(
                dst,
                &r,
                cx - (circle_px as i32) / 2,
                cy - (circle_px as i32) / 2,
                tint,
            );
        }
        if let Some(digit) = skin.texture(&format!("default-{}", i + 1)) {
            let scale = circle_px as f32 / 256.0;
            let dw = (digit.width() as f32 * scale).round().max(1.0) as u32;
            let dh = (digit.height() as f32 * scale).round().max(1.0) as u32;
            let r = imageops::resize(&*digit.image, dw, dh, imageops::FilterType::Lanczos3);
            blit_over(
                dst,
                &r,
                cx - (dw as i32) / 2,
                cy - (dh as i32) / 2,
                [255, 255, 255],
            );
        }
        if let Some(ov) = skin.texture("hitcircleoverlay") {
            let r = imageops::resize(
                &*ov.image,
                circle_px,
                circle_px,
                imageops::FilterType::Lanczos3,
            );
            blit_over(
                dst,
                &r,
                cx - (circle_px as i32) / 2,
                cy - (circle_px as i32) / 2,
                [255, 255, 255],
            );
        }
        if i == 0
            && let Some(ac) = skin.texture("approachcircle")
        {
            let ac_px = 152u32;
            let r = imageops::resize(&*ac.image, ac_px, ac_px, imageops::FilterType::Lanczos3);
            blit_over(
                dst,
                &r,
                cx - (ac_px as i32) / 2,
                cy - (ac_px as i32) / 2,
                tint,
            );
        }
    }

    // 2. Layered modern spinner
    let sp_cx = x0 as i32 + 730;
    let sp_px = 188u32;
    for layer in [
        "spinner-bottom",
        "spinner-glow",
        "spinner-top",
        "spinner-middle",
        "spinner-middle2",
        "spinner-approachcircle",
    ] {
        if let Some(tex) = skin.texture(layer) {
            let r = imageops::resize(&*tex.image, sp_px, sp_px, imageops::FilterType::Lanczos3);
            blit_over(
                dst,
                &r,
                sp_cx - (sp_px as i32) / 2,
                cy - (sp_px as i32) / 2,
                [255, 255, 255],
            );
        }
    }

    // 3. HP bar (scorebar-bg + scorebar-colour at v2 offset (7.5, 7.8) @1x)
    let hp_x = x0 as i32 + 900;
    let hp_y = y0 as i32 + 34;
    if let Some(bg) = skin.texture("scorebar-bg") {
        let bw = (bg.width() as f32 * 0.72).round() as u32;
        let bh = (bg.height() as f32 * 0.72).round() as u32;
        let r = imageops::resize(&*bg.image, bw, bh, imageops::FilterType::Lanczos3);
        blit_over(dst, &r, hp_x, hp_y, [255, 255, 255]);
    }
    if let Some(col) = skin.texture("scorebar-colour") {
        let cw = (col.width() as f32 * 0.72 * 0.78).round() as u32;
        let ch = (col.height() as f32 * 0.72).round() as u32;
        let r = imageops::resize(&*col.image, cw, ch, imageops::FilterType::Lanczos3);
        let ox = (15.0f32 * 0.72).round() as i32;
        let oy = (15.6f32 * 0.72).round() as i32;
        blit_over(dst, &r, hp_x + ox, hp_y + oy, [255, 255, 255]);
    }

    // 4. Score digits sample "98.76%  428x"
    let mut sx = hp_x + 8;
    let sy = hp_y + 84;
    for glyph in [
        "score-9",
        "score-8",
        "score-dot",
        "score-7",
        "score-6",
        "score-percent",
    ] {
        if let Some(tex) = skin.texture(glyph) {
            let gw = (tex.width() as f32 * 0.65).round() as u32;
            let gh = (tex.height() as f32 * 0.65).round() as u32;
            let r = imageops::resize(&*tex.image, gw, gh, imageops::FilterType::Lanczos3);
            blit_over(dst, &r, sx, sy, [255, 255, 255]);
            sx += gw as i32 - 2;
        }
    }
    sx += 26;
    for glyph in ["score-4", "score-2", "score-8", "score-x"] {
        if let Some(tex) = skin.texture(glyph) {
            let gw = (tex.width() as f32 * 0.65).round() as u32;
            let gh = (tex.height() as f32 * 0.65).round() as u32;
            let r = imageops::resize(&*tex.image, gw, gh, imageops::FilterType::Lanczos3);
            blit_over(dst, &r, sx, sy, [255, 255, 255]);
            sx += gw as i32 - 2;
        }
    }

    // 5. Cursor + cursortrail arc
    let cur_x = (x0 + w) as i32 - 140;
    if let Some(trail) = skin.texture("cursortrail") {
        let tr = imageops::resize(&*trail.image, 56, 56, imageops::FilterType::Lanczos3);
        for step in (1..=5).rev() {
            let tx = cur_x - step * 20;
            let ty = cy + (step * step) * 2 - 24;
            blit_over(dst, &tr, tx - 28, ty - 28, [255, 255, 255]);
        }
    }
    if let Some(cur) = skin.texture("cursor") {
        let cr = imageops::resize(&*cur.image, 76, 76, imageops::FilterType::Lanczos3);
        blit_over(dst, &cr, cur_x - 38, cy - 24 - 38, [255, 255, 255]);
    }
}

fn fill_rect(img: &mut RgbaImage, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
    let px = Rgba(color);
    for y in y0..(y0 + h).min(img.height()) {
        for x in x0..(x0 + w).min(img.width()) {
            img.put_pixel(x, y, px);
        }
    }
}

fn draw_border(img: &mut RgbaImage, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
    let px = Rgba(color);
    let x1 = (x0 + w).saturating_sub(1).min(img.width() - 1);
    let y1 = (y0 + h).saturating_sub(1).min(img.height() - 1);
    for x in x0..=x1 {
        img.put_pixel(x, y0, px);
        img.put_pixel(x, y1, px);
    }
    for y in y0..=y1 {
        img.put_pixel(x0, y, px);
        img.put_pixel(x1, y, px);
    }
}

fn draw_checkerboard(img: &mut RgbaImage, x0: u32, y0: u32, w: u32, h: u32) {
    let dark = Rgba([22, 26, 38, 255]);
    let light = Rgba([31, 37, 52, 255]);
    let tile = 10;
    for y in y0..(y0 + h).min(img.height()) {
        for x in x0..(x0 + w).min(img.width()) {
            let odd = (((x - x0) / tile) + ((y - y0) / tile)) % 2 == 1;
            img.put_pixel(x, y, if odd { light } else { dark });
        }
    }
}

fn draw_disc(img: &mut RgbaImage, cx: i32, cy: i32, r: i32, color: [u8; 4]) {
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r * r {
                let x = cx + dx;
                let y = cy + dy;
                if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
                    img.put_pixel(x as u32, y as u32, Rgba(color));
                }
            }
        }
    }
}

fn blit_over(dst: &mut RgbaImage, src: &RgbaImage, ox: i32, oy: i32, tint: [u8; 3]) {
    let tr = tint[0] as f32 / 255.0;
    let tg = tint[1] as f32 / 255.0;
    let tb = tint[2] as f32 / 255.0;
    for sy in 0..src.height() {
        let dy = oy + sy as i32;
        if dy < 0 || dy as u32 >= dst.height() {
            continue;
        }
        for sx in 0..src.width() {
            let dx = ox + sx as i32;
            if dx < 0 || dx as u32 >= dst.width() {
                continue;
            }
            let sp = src.get_pixel(sx, sy);
            let sa = sp[3] as f32 / 255.0;
            if sa <= 0.001 {
                continue;
            }
            let sr = (sp[0] as f32 / 255.0) * tr;
            let sg = (sp[1] as f32 / 255.0) * tg;
            let sb = (sp[2] as f32 / 255.0) * tb;
            let dp = dst.get_pixel(dx as u32, dy as u32);
            let dr = dp[0] as f32 / 255.0;
            let dg = dp[1] as f32 / 255.0;
            let db = dp[2] as f32 / 255.0;
            let da = dp[3] as f32 / 255.0;
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 1e-6 {
                continue;
            }
            let inv = 1.0 / out_a;
            let or = ((sr * sa + dr * da * (1.0 - sa)) * inv).clamp(0.0, 1.0);
            let og = ((sg * sa + dg * da * (1.0 - sa)) * inv).clamp(0.0, 1.0);
            let ob = ((sb * sa + db * da * (1.0 - sa)) * inv).clamp(0.0, 1.0);
            dst.put_pixel(
                dx as u32,
                dy as u32,
                Rgba([
                    (or * 255.0).round() as u8,
                    (og * 255.0).round() as u8,
                    (ob * 255.0).round() as u8,
                    (out_a.clamp(0.0, 1.0) * 255.0).round() as u8,
                ]),
            );
        }
    }
}

fn draw_text(
    img: &mut RgbaImage,
    font: &FontRef<'_>,
    text: &str,
    scale: f32,
    start_x: f32,
    baseline_y: f32,
    color: [u8; 4],
) {
    let scaled = font.as_scaled(PxScale::from(scale));
    let mut pen_x = start_x;
    let mut prev = None;
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, id);
        }
        let g =
            id.with_scale_and_position(PxScale::from(scale), ab_glyph::point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(g) {
            let bb = outlined.px_bounds();
            outlined.draw(|rx, ry, cov| {
                let px = bb.min.x as i32 + rx as i32;
                let py = bb.min.y as i32 + ry as i32;
                if px >= 0
                    && py >= 0
                    && (px as u32) < img.width()
                    && (py as u32) < img.height()
                    && cov > 0.005
                {
                    let sa = (color[3] as f32 / 255.0) * cov;
                    let dp = img.get_pixel(px as u32, py as u32);
                    let inv = 1.0 - sa;
                    let r = (color[0] as f32 * sa + dp[0] as f32 * inv).round() as u8;
                    let g = (color[1] as f32 * sa + dp[1] as f32 * inv).round() as u8;
                    let b = (color[2] as f32 * sa + dp[2] as f32 * inv).round() as u8;
                    img.put_pixel(px as u32, py as u32, Rgba([r, g, b, 255]));
                }
            });
        }
        pen_x += scaled.h_advance(id);
        prev = Some(id);
    }
}
