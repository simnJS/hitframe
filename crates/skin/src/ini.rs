//! Tolerant `skin.ini` parser matching osu!stable conventions.

use crate::SkinIni;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    General,
    Colours,
    Fonts,
    Other,
}

/// Parse a `skin.ini` document. Missing or malformed fields fall back to
/// osu!stable defaults (`SkinIni::default()`).
pub fn parse_skin_ini(input: &str) -> SkinIni {
    let mut ini = SkinIni::default();
    let mut section = Section::None;
    let mut combos: [Option<[u8; 3]>; 8] = [None; 8];

    // Strip leading UTF-8 BOM if present.
    let content = input.strip_prefix('\u{feff}').unwrap_or(input);

    for raw_line in content.lines() {
        // Strip inline `//` comments.
        let line = match raw_line.find("//") {
            Some(idx) => &raw_line[..idx],
            None => raw_line,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
            let name = line[1..line.len() - 1].trim().to_ascii_lowercase();
            section = match name.as_str() {
                "general" => Section::General,
                "colours" | "colors" => Section::Colours,
                "fonts" => Section::Fonts,
                _ => Section::Other,
            };
            continue;
        }

        let Some((raw_key, raw_val)) = line.split_once(':') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let val = raw_val.trim();
        if key.is_empty() || val.is_empty() {
            continue;
        }

        match section {
            Section::General => parse_general(&mut ini, &key, val),
            Section::Colours => parse_colours(&mut ini, &mut combos, &key, val),
            Section::Fonts => parse_fonts(&mut ini, &key, val),
            Section::None | Section::Other => {}
        }
    }

    let parsed_combos: Vec<[u8; 3]> = combos.into_iter().flatten().collect();
    if !parsed_combos.is_empty() {
        ini.combo_colors = parsed_combos;
    }

    ini
}

fn parse_general(ini: &mut SkinIni, key: &str, val: &str) {
    match key {
        "name" => ini.name = val.to_string(),
        "author" => ini.author = val.to_string(),
        "version" => {
            if val.eq_ignore_ascii_case("latest") {
                ini.version = 2.7;
            } else if let Ok(v) = val.parse::<f32>()
                && v.is_finite()
                && v > 0.0
            {
                ini.version = v;
            }
        }
        "animationframerate" => {
            if let Ok(v) = val.parse::<f32>()
                && v.is_finite()
            {
                ini.animation_framerate = if v > 0.0 { Some(v) } else { None };
            }
        }
        "cursorcentre" => {
            if let Some(b) = parse_bool(val) {
                ini.cursor_centre = b;
            }
        }
        "cursorexpand" => {
            if let Some(b) = parse_bool(val) {
                ini.cursor_expand = b;
            }
        }
        "cursorrotate" => {
            if let Some(b) = parse_bool(val) {
                ini.cursor_rotate = b;
            }
        }
        "cursortrailrotate" => {
            if let Some(b) = parse_bool(val) {
                ini.cursor_trail_rotate = b;
            }
        }
        // osu!stable historically accepted both spellings (including the infamous typo).
        "hitcircleoverlayabovenumber" | "hitcircleoverlayabovenumer" => {
            if let Some(b) = parse_bool(val) {
                ini.hit_circle_overlay_above_number = b;
            }
        }
        "sliderballflip" => {
            if let Some(b) = parse_bool(val) {
                ini.slider_ball_flip = b;
            }
        }
        "allowsliderballtint" => {
            if let Some(b) = parse_bool(val) {
                ini.allow_slider_ball_tint = b;
            }
        }
        "spinnerfadeplayfield" => {
            if let Some(b) = parse_bool(val) {
                ini.spinner_fade_playfield = b;
            }
        }
        "spinnernoblink" => {
            if let Some(b) = parse_bool(val) {
                ini.spinner_no_blink = b;
            }
        }
        "layeredhitsounds" => {
            if let Some(b) = parse_bool(val) {
                ini.layered_hit_sounds = b;
            }
        }
        _ => {}
    }
}

fn parse_colours(ini: &mut SkinIni, combos: &mut [Option<[u8; 3]>; 8], key: &str, val: &str) {
    if let Some(rest) = key.strip_prefix("combo")
        && let Ok(idx) = rest.parse::<usize>()
        && (1..=8).contains(&idx)
    {
        if let Some(rgb) = parse_rgb(val) {
            combos[idx - 1] = Some(rgb);
        }
        return;
    }

    match key {
        "sliderborder" => {
            if let Some(rgb) = parse_rgb(val) {
                ini.slider_border = rgb;
            }
        }
        "slidertrackoverride" => {
            if let Some(rgb) = parse_rgb(val) {
                ini.slider_track_override = Some(rgb);
            }
        }
        "sliderball" => {
            if let Some(rgb) = parse_rgb(val) {
                ini.slider_ball = Some(rgb);
            }
        }
        "spinnerbackground" => {
            if let Some(rgb) = parse_rgb(val) {
                ini.spinner_background = Some(rgb);
            }
        }
        "starbreakadditive" => {
            if let Some(rgb) = parse_rgb(val) {
                ini.star_break_additive = rgb;
            }
        }
        "inputoverlaytext" => {
            if let Some(rgb) = parse_rgb(val) {
                ini.input_overlay_text = rgb;
            }
        }
        _ => {}
    }
}

fn parse_fonts(ini: &mut SkinIni, key: &str, val: &str) {
    match key {
        "hitcircleprefix" => ini.hit_circle_prefix = normalize_prefix(val),
        "hitcircleoverlap" => {
            if let Ok(v) = val.parse::<i32>() {
                ini.hit_circle_overlap = v;
            }
        }
        "scoreprefix" => ini.score_prefix = normalize_prefix(val),
        "scoreoverlap" => {
            if let Ok(v) = val.parse::<i32>() {
                ini.score_overlap = v;
            }
        }
        "comboprefix" => ini.combo_prefix = normalize_prefix(val),
        "combooverlap" => {
            if let Ok(v) = val.parse::<i32>() {
                ini.combo_overlap = v;
            }
        }
        _ => {}
    }
}

fn normalize_prefix(val: &str) -> String {
    val.trim()
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string()
}

fn parse_bool(val: &str) -> Option<bool> {
    match val.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Some(true),
        "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn parse_rgb(val: &str) -> Option<[u8; 3]> {
    let mut parts = val.split(',').map(|p| p.trim());
    let r: u8 = parts.next()?.parse().ok()?;
    let g: u8 = parts.next()?.parse().ok()?;
    let b: u8 = parts.next()?.parse().ok()?;
    // Tolerate an optional 4th alpha component used by some osu! skins,
    // reject trailing garbage beyond 4 components.
    if let Some(a) = parts.next()
        && a.parse::<u8>().is_err()
    {
        return None;
    }
    if parts.next().is_some() {
        return None;
    }
    Some([r, g, b])
}
