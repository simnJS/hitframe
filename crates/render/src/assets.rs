//! Skin elements the renderer draws, resolved once into atlas entries.

use std::collections::HashMap;
use std::sync::Arc;

use osu_skin::{Skin, SkinIni};

use crate::atlas::{AtlasBuilder, Tex};
use crate::text::{SkinFont, TtfFont};

/// Animation frames (empty when the skin has none).
#[derive(Debug, Clone, Default)]
pub struct Anim {
    pub frames: Vec<Tex>,
}

impl Anim {
    pub fn first(&self) -> Option<&Tex> {
        self.frames.first()
    }

    /// Frame at `elapsed` ms after the start, `frame_ms` per frame.
    pub fn frame(&self, elapsed: f64, frame_ms: f64, looping: bool) -> Option<&Tex> {
        if self.frames.is_empty() {
            return None;
        }
        let n = self.frames.len();
        let i = if frame_ms > 0.0 {
            (elapsed.max(0.0) / frame_ms) as usize
        } else {
            0
        };
        Some(&self.frames[if looping { i % n } else { i.min(n - 1) }])
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }
}

/// Mod acronym -> `selection-mod-*` element name.
const MOD_ICONS: &[(&str, &str)] = &[
    ("EZ", "easy"),
    ("NF", "nofail"),
    ("HT", "halftime"),
    ("DC", "halftime"),
    ("HR", "hardrock"),
    ("SD", "suddendeath"),
    ("PF", "perfect"),
    ("DT", "doubletime"),
    ("NC", "nightcore"),
    ("HD", "hidden"),
    ("FL", "flashlight"),
    ("RX", "relax"),
    ("AP", "relax2"),
    ("SO", "spunout"),
    ("AT", "autoplay"),
    ("CN", "cinema"),
    ("V2", "scorev2"),
    ("SV2", "scorev2"),
    ("TD", "touchdevice"),
    ("TP", "target"),
    ("MR", "mirror"),
    ("FI", "fadein"),
];

/// Cursor behaviour flags of the skin the cursor comes from.
#[derive(Debug, Clone, Copy)]
pub struct CursorIni {
    pub centre: bool,
    pub expand: bool,
    pub rotate: bool,
    pub trail_rotate: bool,
}

impl CursorIni {
    fn of(ini: &SkinIni) -> CursorIni {
        CursorIni {
            centre: ini.cursor_centre,
            expand: ini.cursor_expand,
            rotate: ini.cursor_rotate,
            trail_rotate: ini.cursor_trail_rotate,
        }
    }
}

/// Grade letters of the results screen (`ranking-*`), in [`osu_sim::Grade`]
/// order: XH, X, SH, S, A, B, C, D.
pub const GRADE_ELEMENTS: [&str; 8] = ["xh", "x", "sh", "s", "a", "b", "c", "d"];

#[derive(Clone)]
pub struct Assets {
    pub ini: SkinIni,
    pub hitcircle: Option<Tex>,
    pub hitcircle_overlay: Anim,
    pub slider_start: Option<Tex>,
    pub slider_start_overlay: Anim,
    pub slider_end: Option<Tex>,
    pub slider_end_overlay: Anim,
    pub approach: Option<Tex>,
    pub reverse_arrow: Option<Tex>,
    pub slider_tick: Option<Tex>,
    pub follow_circle: Anim,
    pub slider_ball: Anim,
    pub slider_ball_nd: Option<Tex>,
    pub slider_ball_spec: Option<Tex>,
    pub follow_point: Anim,
    pub hit0: Anim,
    pub hit50: Anim,
    pub hit100: Anim,
    pub hit300: Anim,
    pub cursor: Option<Tex>,
    pub cursor_middle: Option<Tex>,
    pub cursor_trail: Option<Tex>,
    /// Flags of the skin providing the cursor.
    pub cursor_ini: CursorIni,
    /// Hit lighting glow.
    pub lighting: Option<Tex>,
    /// `ranking-*` grade letters, see [`GRADE_ELEMENTS`].
    pub grades: [Option<Tex>; 8],
    pub spinner_glow: Option<Tex>,
    pub spinner_bottom: Option<Tex>,
    pub spinner_top: Option<Tex>,
    pub spinner_middle: Option<Tex>,
    pub spinner_middle2: Option<Tex>,
    pub spinner_background: Option<Tex>,
    pub spinner_circle: Option<Tex>,
    pub spinner_metre: Option<Tex>,
    pub spinner_approach: Option<Tex>,
    pub spinner_clear: Option<Tex>,
    pub spinner_spin: Option<Tex>,
    pub spinner_rpm: Option<Tex>,
    pub scorebar_bg: Option<Tex>,
    pub scorebar_colour: Anim,
    pub scorebar_marker: Option<Tex>,
    pub scorebar_ki: Option<Tex>,
    pub scorebar_kidanger: Option<Tex>,
    pub scorebar_kidanger2: Option<Tex>,
    pub input_background: Option<Tex>,
    pub input_key: Option<Tex>,
    pub mod_icons: HashMap<String, Tex>,
    pub hitcircle_font: SkinFont,
    pub score_font: SkinFont,
    pub combo_font: SkinFont,
    /// UI text (Exo 2) by role.
    pub text: TextFonts,
}

/// Exo 2 rasterised at the sizes the HUD uses.
#[derive(Clone)]
pub struct TextFonts {
    pub small: TtfFont,
    pub bold_small: TtfFont,
    pub bold_medium: TtfFont,
    pub bold_large: TtfFont,
}

/// HUD text sizes, in HUD units (768-high skin space).
pub const TEXT_SMALL: f32 = 15.0;
pub const TEXT_MEDIUM: f32 = 22.0;
pub const TEXT_LARGE: f32 = 34.0;

impl Assets {
    /// Resolve every element of `skin` into `atlas`. `hud_scale` (screen px
    /// per HUD unit) sets the pixel sizes text is rasterised at; `extra_chars`
    /// lists non-ASCII characters some text will need.
    pub fn load(
        skin: &Skin,
        atlas: &mut AtlasBuilder,
        hud_scale: f32,
        extra_chars: &str,
        builtin_cursor: bool,
    ) -> Assets {
        // The built-in skin's cursor instead of the skin's, when asked.
        let builtin = builtin_cursor.then(Skin::builtin_arc);
        let cursor_skin: &Skin = builtin.as_deref().unwrap_or(skin);
        let mut one = |name: &str| {
            skin.texture(name)
                .and_then(|t| atlas.add_shared(&t.image, t.scale))
        };
        let hitcircle = one("hitcircle");
        let slider_start = one("sliderstartcircle");
        let slider_end = one("sliderendcircle");
        let approach = one("approachcircle");
        let reverse_arrow = one("reversearrow");
        let slider_tick = one("sliderscorepoint");
        let slider_ball_nd = one("sliderb-nd");
        let slider_ball_spec = one("sliderb-spec");
        let lighting = one("lighting");
        let grades = GRADE_ELEMENTS.map(|g| one(&format!("ranking-{g}")));
        let spinner_glow = one("spinner-glow");
        let spinner_bottom = one("spinner-bottom");
        let spinner_top = one("spinner-top");
        let spinner_middle = one("spinner-middle");
        let spinner_middle2 = one("spinner-middle2");
        let spinner_background = one("spinner-background");
        let spinner_circle = one("spinner-circle");
        let spinner_metre = one("spinner-metre");
        let spinner_approach = one("spinner-approachcircle");
        let spinner_clear = one("spinner-clear");
        let spinner_spin = one("spinner-spin");
        let spinner_rpm = one("spinner-rpm");
        let scorebar_bg = one("scorebar-bg");
        let scorebar_marker = one("scorebar-marker");
        let scorebar_ki = one("scorebar-ki");
        let scorebar_kidanger = one("scorebar-kidanger");
        let scorebar_kidanger2 = one("scorebar-kidanger2");
        let input_background = one("inputoverlay-background");
        let input_key = one("inputoverlay-key");
        let mut mod_icons = HashMap::new();
        for (acronym, name) in MOD_ICONS {
            if let Some(t) = one(&format!("selection-mod-{name}")) {
                mod_icons.insert(acronym.to_string(), t);
            }
        }

        let mut cursor_one = |name: &str| {
            cursor_skin
                .texture(name)
                .and_then(|t| atlas.add_shared(&t.image, t.scale))
        };
        let cursor = cursor_one("cursor");
        let cursor_middle = cursor_one("cursormiddle");
        let cursor_trail = cursor_one("cursortrail");
        let cursor_ini = CursorIni::of(&cursor_skin.ini);

        let mut anim = |name: &str, dash: bool| Anim {
            frames: skin
                .animation(name, dash)
                .into_iter()
                .filter_map(|t| atlas.add_shared(&t.image, t.scale))
                .collect(),
        };
        let hitcircle_overlay = anim("hitcircleoverlay", true);
        let slider_start_overlay = anim("sliderstartcircleoverlay", true);
        let slider_end_overlay = anim("sliderendcircleoverlay", true);
        let follow_circle = anim("sliderfollowcircle", true);
        let slider_ball = anim("sliderb", false);
        let follow_point = anim("followpoint", true);
        let hit0 = anim("hit0", true);
        let hit50 = anim("hit50", true);
        let hit100 = anim("hit100", true);
        let hit300 = anim("hit300", true);
        let scorebar_colour = anim("scorebar-colour", true);

        let ini = skin.ini.clone();
        let hitcircle_font =
            SkinFont::load(skin, atlas, &ini.hit_circle_prefix, ini.hit_circle_overlap);
        let score_font = SkinFont::load(skin, atlas, &ini.score_prefix, ini.score_overlap);
        let combo_font = SkinFont::load(skin, atlas, &ini.combo_prefix, ini.combo_overlap);

        let regular = Arc::new(
            fontdue::Font::from_bytes(osu_skin::fonts::REGULAR, fontdue::FontSettings::default())
                .expect("bundled Exo 2 Regular"),
        );
        let bold = Arc::new(
            fontdue::Font::from_bytes(osu_skin::fonts::BOLD, fontdue::FontSettings::default())
                .expect("bundled Exo 2 Bold"),
        );
        let px = |units: f32| units * hud_scale;
        let text = TextFonts {
            small: TtfFont::new(regular, px(TEXT_SMALL), extra_chars, atlas),
            bold_small: TtfFont::new(bold.clone(), px(TEXT_SMALL), "", atlas),
            bold_medium: TtfFont::new(bold.clone(), px(TEXT_MEDIUM), extra_chars, atlas),
            bold_large: TtfFont::new(bold, px(TEXT_LARGE), "", atlas),
        };

        Assets {
            ini,
            hitcircle,
            hitcircle_overlay,
            slider_start,
            slider_start_overlay,
            slider_end,
            slider_end_overlay,
            approach,
            reverse_arrow,
            slider_tick,
            follow_circle,
            slider_ball,
            slider_ball_nd,
            slider_ball_spec,
            follow_point,
            hit0,
            hit50,
            hit100,
            hit300,
            cursor,
            cursor_middle,
            cursor_trail,
            cursor_ini,
            lighting,
            grades,
            spinner_glow,
            spinner_bottom,
            spinner_top,
            spinner_middle,
            spinner_middle2,
            spinner_background,
            spinner_circle,
            spinner_metre,
            spinner_approach,
            spinner_clear,
            spinner_spin,
            spinner_rpm,
            scorebar_bg,
            scorebar_colour,
            scorebar_marker,
            scorebar_ki,
            scorebar_kidanger,
            scorebar_kidanger2,
            input_background,
            input_key,
            mod_icons,
            hitcircle_font,
            score_font,
            combo_font,
            text,
        }
    }
}
