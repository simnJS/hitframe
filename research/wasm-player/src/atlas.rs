//! Pack `osu-skin` textures into a single 2048x2048 RGBA texture atlas so the
//! entire playfield renders with minimal bind groups and WebGL2-safe limits.

use std::collections::HashMap;

use image::RgbaImage;
use osu_skin::Skin;

pub const ATLAS_SIZE: u32 = 2048;
const PADDING: u32 = 2;

#[derive(Debug, Clone, Copy)]
pub struct AtlasRegion {
    /// Normalized UV rect: `[u0, v0, u1, v1]`.
    pub uv: [f32; 4],
    /// Logical texture size in osu! 640x480 skin space (`pixel_size / scale`).
    pub logical_size: [f32; 2],
}

pub struct SkinAtlas {
    pub image: RgbaImage,
    pub regions: HashMap<String, AtlasRegion>,
    pub source_texture_count: usize,
    pub source_texture_bytes: usize,
}

/// Names of the gameplay sprites packed into the atlas.
const SPRITE_NAMES: &[&str] = &[
    "hitcircle",
    "hitcircleoverlay",
    "approachcircle",
    "sliderb0",
    "sliderfollowcircle",
    "sliderscorepoint",
    "reversearrow",
    "followpoint",
    "cursor",
    "cursortrail",
    "lighting",
    "hit300",
    "hit100",
    "hit50",
    "hit0",
    "default-0",
    "default-1",
    "default-2",
    "default-3",
    "default-4",
    "default-5",
    "default-6",
    "default-7",
    "default-8",
    "default-9",
];

impl SkinAtlas {
    pub fn build(skin: &Skin) -> Self {
        let mut entries: Vec<(&str, &osu_skin::Texture)> = Vec::new();
        for &name in SPRITE_NAMES {
            if let Some(tex) = skin.texture(name) {
                entries.push((name, tex));
            }
        }
        // Sort tallest-first for compact shelf packing.
        entries.sort_by_key(|a| std::cmp::Reverse(a.1.height()));

        let mut atlas = RgbaImage::new(ATLAS_SIZE, ATLAS_SIZE);
        let mut regions = HashMap::with_capacity(entries.len() + 1);

        // Reserve a 4x4 opaque white pixel block at (1, 1) for solid quads.
        for y in 0..6 {
            for x in 0..6 {
                atlas.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        regions.insert(
            "__white".to_string(),
            AtlasRegion {
                uv: [
                    2.0 / ATLAS_SIZE as f32,
                    2.0 / ATLAS_SIZE as f32,
                    4.0 / ATLAS_SIZE as f32,
                    4.0 / ATLAS_SIZE as f32,
                ],
                logical_size: [1.0, 1.0],
            },
        );

        let mut cursor_x = 8u32;
        let mut cursor_y = 2u32;
        let mut shelf_h = 8u32;

        for (name, tex) in entries {
            let w = tex.width();
            let h = tex.height();
            if w + PADDING * 2 > ATLAS_SIZE || h + PADDING * 2 > ATLAS_SIZE {
                continue;
            }
            if cursor_x + w + PADDING > ATLAS_SIZE {
                cursor_x = PADDING;
                cursor_y += shelf_h + PADDING;
                shelf_h = 0;
            }
            if cursor_y + h + PADDING > ATLAS_SIZE {
                break;
            }

            // Blit pixels into atlas.
            let src = &tex.image;
            for y in 0..h {
                for x in 0..w {
                    atlas.put_pixel(cursor_x + x, cursor_y + y, *src.get_pixel(x, y));
                }
            }

            let inv = 1.0 / ATLAS_SIZE as f32;
            regions.insert(
                name.to_string(),
                AtlasRegion {
                    uv: [
                        (cursor_x as f32 + 0.5) * inv,
                        (cursor_y as f32 + 0.5) * inv,
                        ((cursor_x + w) as f32 - 0.5) * inv,
                        ((cursor_y + h) as f32 - 0.5) * inv,
                    ],
                    logical_size: [w as f32 / tex.scale, h as f32 / tex.scale],
                },
            );

            cursor_x += w + PADDING;
            shelf_h = shelf_h.max(h);
        }

        // Measure total raw RGBA bytes stored inside the Skin object itself.
        let source_texture_count = skin.textures.len();
        let source_texture_bytes: usize =
            skin.textures.values().map(|t| t.image.as_raw().len()).sum();

        Self {
            image: atlas,
            regions,
            source_texture_count,
            source_texture_bytes,
        }
    }

    pub fn get(&self, name: &str) -> Option<AtlasRegion> {
        self.regions.get(name).copied()
    }
}
