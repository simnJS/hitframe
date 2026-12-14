//! Screen layout, like osu!stable: the 512x384 playfield is scaled to 80 %
//! of the frame height (scale = height / 480), centred, and shifted down by
//! 8 osu! px; the HUD lives in a 768-unit-high skin space (one unit = one
//! @1x skin texture pixel, osu!'s 1024x768 reference) as wide as the frame's
//! aspect ratio makes it.

use glam::Vec2;

/// osu! px the playfield is shifted down by, as in osu!stable.
pub const PLAYFIELD_SHIFT_Y: f32 = 8.0;
/// Height of the HUD skin space, in units.
pub const HUD_HEIGHT: f32 = 768.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// Screen px per osu! px.
    pub playfield_scale: f32,
    /// Screen position of osu! px (0, 0).
    pub playfield_offset: Vec2,
    /// Screen px per HUD unit (= per @1x skin pixel), the user's HUD size
    /// multiplier included.
    pub hud_scale: f32,
    /// Width of the HUD space in units (768 x aspect ratio at HUD size 1).
    pub hud_width: f32,
    /// Height of the HUD space in units (768 at HUD size 1).
    pub hud_height: f32,
    /// Screen px per @1x skin pixel for elements outside the HUD (cursor,
    /// spinner): `height / 768`, whatever the HUD size.
    pub skin_scale: f32,
}

impl Layout {
    pub fn new(width: u32, height: u32) -> Layout {
        Layout::scaled(width, height, 1.0, 1.0)
    }

    /// Layout with the playfield and the HUD resized by `playfield` and `hud`
    /// (1.0 = osu!stable). The playfield stays centred; the HUD keeps its
    /// anchors on the frame edges.
    pub fn scaled(width: u32, height: u32, playfield: f32, hud: f32) -> Layout {
        let (w, h) = (width as f32, height as f32);
        // Fit the 640x480 reference (playfield + margins) in the frame.
        let playfield_scale = (h / 480.0).min(w / 640.0) * playfield;
        let playfield_offset = Vec2::new(
            (w - 512.0 * playfield_scale) / 2.0,
            (h - 384.0 * playfield_scale) / 2.0 + PLAYFIELD_SHIFT_Y * playfield_scale,
        );
        let skin_scale = h / HUD_HEIGHT;
        let hud_scale = skin_scale * hud;
        Layout {
            width: w,
            height: h,
            playfield_scale,
            playfield_offset,
            hud_scale,
            hud_width: w / hud_scale,
            hud_height: h / hud_scale,
            skin_scale,
        }
    }

    /// Screen position (px) of an osu! playfield position.
    pub fn osu_to_screen(&self, p: Vec2) -> Vec2 {
        self.playfield_offset + p * self.playfield_scale
    }

    /// Playfield position of a screen position.
    pub fn screen_to_osu(&self, p: Vec2) -> Vec2 {
        (p - self.playfield_offset) / self.playfield_scale
    }

    /// Screen position of a HUD-space position.
    pub fn hud_to_screen(&self, p: Vec2) -> Vec2 {
        p * self.hud_scale
    }

    /// Screen px per @1x texture px for hit-object sprites of a map whose
    /// circle radius is `radius` osu! px: a 128 px (@1x) hit circle texture
    /// spans one circle diameter.
    pub fn object_scale(&self, radius: f32) -> f32 {
        radius / 64.0 * self.playfield_scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playfield_1080p() {
        let l = Layout::new(1920, 1080);
        assert_eq!(l.playfield_scale, 2.25);
        // 512 osu px = 1152 screen px, centred: (1920 - 1152) / 2 = 384.
        assert_eq!(l.osu_to_screen(Vec2::ZERO), Vec2::new(384.0, 108.0 + 18.0));
        assert_eq!(
            l.osu_to_screen(Vec2::new(512.0, 384.0)),
            Vec2::new(1536.0, 972.0 + 18.0)
        );
        // Playfield centre is the frame centre, shifted down by 8 osu px.
        assert_eq!(
            l.osu_to_screen(Vec2::new(256.0, 192.0)),
            Vec2::new(960.0, 540.0 + 18.0)
        );
        let p = Vec2::new(123.0, 45.0);
        assert!((l.screen_to_osu(l.osu_to_screen(p)) - p).length() < 1e-4);
    }

    #[test]
    fn hud_space() {
        let l = Layout::new(1920, 1080);
        assert!((l.hud_width - 1365.333).abs() < 0.01);
        assert_eq!(
            l.hud_to_screen(Vec2::new(0.0, 768.0)),
            Vec2::new(0.0, 1080.0)
        );
        let l = Layout::new(1024, 768);
        assert_eq!(l.hud_scale, 1.0);
        assert_eq!(l.hud_width, 1024.0);
    }

    #[test]
    fn object_scale_matches_circle_size() {
        let l = Layout::new(640, 480);
        // CS4: radius 36.48 osu px; a 128 px @1x circle spans 72.96 osu px.
        let s = l.object_scale(36.48);
        assert!((128.0 * s - 72.96).abs() < 1e-3);
    }

    #[test]
    fn scaled_playfield_stays_centred_and_hud_anchored() {
        let l = Layout::scaled(1920, 1080, 0.5, 2.0);
        assert_eq!(l.playfield_scale, 1.125);
        assert_eq!(
            l.osu_to_screen(Vec2::new(256.0, 192.0)),
            Vec2::new(960.0, 540.0 + 9.0)
        );
        assert_eq!(l.hud_scale, 2.8125);
        assert_eq!(l.skin_scale, 1.40625);
        assert_eq!(l.hud_height, 384.0);
        // The HUD space's bottom right corner is the frame's.
        assert_eq!(
            l.hud_to_screen(Vec2::new(l.hud_width, l.hud_height)),
            Vec2::new(1920.0, 1080.0)
        );
        assert_eq!(
            Layout::scaled(1920, 1080, 1.0, 1.0),
            Layout::new(1920, 1080)
        );
    }

    #[test]
    fn narrow_frames_fit_width() {
        let l = Layout::new(480, 720);
        assert_eq!(l.playfield_scale, 0.75);
        assert_eq!(l.osu_to_screen(Vec2::ZERO).x, 48.0);
    }
}
