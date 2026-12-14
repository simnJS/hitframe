//! Texture atlas: every skin element and glyph the renderer draws is packed
//! into the layers of one mipmapped texture array, so a whole frame of
//! sprites is a single instanced draw.

use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec2;
use image::RgbaImage;

/// Side of an atlas layer, in texels.
pub const PAGE_SIZE: u32 = 2048;
/// Mip levels of the atlas (1, 1/2, 1/4, 1/8, 1/16).
pub const MIP_LEVELS: u32 = 5;
/// Gutter around each entry (edge texels replicated), and the placement
/// alignment: a multiple of 2^(MIP_LEVELS-1) keeps entries mip-aligned.
const PAD: u32 = 16;

/// Where a texture lives in the atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tex {
    pub layer: u32,
    /// u0, v0, u1, v1.
    pub uv: [f32; 4],
    /// Size in @1x skin pixels (image size / texture scale).
    pub size: Vec2,
}

impl Tex {
    /// The same texture, cropped to the fraction `[x0, x1] x [y0, y1]` of it.
    pub fn crop(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Tex {
        let [u0, v0, u1, v1] = self.uv;
        let du = u1 - u0;
        let dv = v1 - v0;
        Tex {
            layer: self.layer,
            uv: [u0 + du * x0, v0 + dv * y0, u0 + du * x1, v0 + dv * y1],
            size: Vec2::new(self.size.x * (x1 - x0), self.size.y * (y1 - y0)),
        }
    }
}

struct Shelf {
    y: u32,
    height: u32,
    x: u32,
}

struct Page {
    image: RgbaImage,
    shelves: Vec<Shelf>,
    next_y: u32,
}

/// CPU side of the atlas while it is being filled.
pub struct AtlasBuilder {
    pages: Vec<Page>,
    by_ptr: HashMap<usize, Tex>,
}

impl Default for AtlasBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl AtlasBuilder {
    pub fn new() -> Self {
        Self {
            pages: Vec::new(),
            by_ptr: HashMap::new(),
        }
    }

    /// Add a shared skin image (deduplicated by pointer). `scale` is the skin
    /// texture scale (2.0 for @2x).
    pub fn add_shared(&mut self, image: &Arc<RgbaImage>, scale: f32) -> Option<Tex> {
        let key = Arc::as_ptr(image) as usize;
        if let Some(t) = self.by_ptr.get(&key) {
            let mut t = *t;
            t.size = Vec2::new(image.width() as f32, image.height() as f32) / scale.max(0.01);
            return Some(t);
        }
        let t = self.add(image, scale)?;
        self.by_ptr.insert(key, t);
        Some(t)
    }

    /// Add an image (straight alpha). Returns `None` for empty images.
    pub fn add(&mut self, image: &RgbaImage, scale: f32) -> Option<Tex> {
        let (w0, h0) = image.dimensions();
        if w0 == 0 || h0 == 0 {
            return None;
        }
        let size = Vec2::new(w0 as f32, h0 as f32) / scale.max(0.01);
        // Oversized images are downscaled to fit a page; `size` keeps their
        // display size.
        let max = PAGE_SIZE - 2 * PAD;
        let resized;
        let img = if w0 > max || h0 > max {
            let k = max as f32 / w0.max(h0) as f32;
            let w = ((w0 as f32 * k) as u32).clamp(1, max);
            let h = ((h0 as f32 * k) as u32).clamp(1, max);
            resized = image::imageops::resize(image, w, h, image::imageops::FilterType::Triangle);
            &resized
        } else {
            image
        };
        let (w, h) = img.dimensions();
        let cell_w = align(w + 2 * PAD);
        let cell_h = align(h + 2 * PAD);
        let (page, x, y) = self.allocate(cell_w, cell_h);
        blit_premultiplied(&mut self.pages[page].image, img, x + PAD, y + PAD);
        let s = PAGE_SIZE as f32;
        Some(Tex {
            layer: page as u32,
            uv: [
                (x + PAD) as f32 / s,
                (y + PAD) as f32 / s,
                (x + PAD + w) as f32 / s,
                (y + PAD + h) as f32 / s,
            ],
            size,
        })
    }

    fn allocate(&mut self, w: u32, h: u32) -> (usize, u32, u32) {
        for (pi, page) in self.pages.iter_mut().enumerate() {
            for shelf in page.shelves.iter_mut() {
                if h <= shelf.height && h * 2 > shelf.height && shelf.x + w <= PAGE_SIZE {
                    let x = shelf.x;
                    shelf.x += w;
                    return (pi, x, shelf.y);
                }
            }
            if page.next_y + h <= PAGE_SIZE {
                let y = page.next_y;
                page.next_y += h;
                page.shelves.push(Shelf { y, height: h, x: w });
                return (pi, 0, y);
            }
        }
        let mut page = Page {
            image: RgbaImage::new(PAGE_SIZE, PAGE_SIZE),
            shelves: Vec::new(),
            next_y: h,
        };
        page.shelves.push(Shelf {
            y: 0,
            height: h,
            x: w,
        });
        self.pages.push(page);
        (self.pages.len() - 1, 0, 0)
    }

    /// Mip chain of every layer: `levels[mip][layer]`, premultiplied RGBA.
    pub fn into_mips(self) -> Vec<Vec<RgbaImage>> {
        let mut base: Vec<RgbaImage> = self.pages.into_iter().map(|p| p.image).collect();
        if base.is_empty() {
            base.push(RgbaImage::new(PAGE_SIZE, PAGE_SIZE));
        }
        let mut levels = vec![base];
        for _ in 1..MIP_LEVELS {
            let next: Vec<RgbaImage> = levels.last().unwrap().iter().map(downsample).collect();
            levels.push(next);
        }
        levels
    }
}

fn align(v: u32) -> u32 {
    v.div_ceil(PAD) * PAD
}

/// Copy `src` (straight alpha) premultiplied into `dst` at (x, y), and
/// replicate its edge texels into the surrounding gutter.
fn blit_premultiplied(dst: &mut RgbaImage, src: &RgbaImage, x: u32, y: u32) {
    let (w, h) = src.dimensions();
    let dw = dst.width() as usize;
    let s = src.as_raw();
    let d: &mut [u8] = dst.as_mut();
    let premul = |p: &[u8]| -> [u8; 4] {
        let a = p[3] as u32;
        [
            ((p[0] as u32 * a + 127) / 255) as u8,
            ((p[1] as u32 * a + 127) / 255) as u8,
            ((p[2] as u32 * a + 127) / 255) as u8,
            p[3],
        ]
    };
    let pad = PAD as i64;
    for row in -pad..h as i64 + pad {
        let sy = row.clamp(0, h as i64 - 1) as usize;
        let dy = (y as i64 + row) as usize;
        let srow = &s[sy * w as usize * 4..(sy + 1) * w as usize * 4];
        let drow = &mut d[dy * dw * 4..(dy + 1) * dw * 4];
        for col in -pad..w as i64 + pad {
            let sx = col.clamp(0, w as i64 - 1) as usize;
            let dx = (x as i64 + col) as usize;
            let px = premul(&srow[sx * 4..sx * 4 + 4]);
            drow[dx * 4..dx * 4 + 4].copy_from_slice(&px);
        }
    }
}

/// 2x2 box filter (premultiplied data).
fn downsample(src: &RgbaImage) -> RgbaImage {
    let (w, h) = ((src.width() / 2).max(1), (src.height() / 2).max(1));
    let sw = src.width() as usize;
    let s = src.as_raw();
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h as usize {
        let r0 = &s[(2 * y) * sw * 4..(2 * y + 1) * sw * 4];
        let r1 = &s[(2 * y + 1) * sw * 4..(2 * y + 2) * sw * 4];
        let o = &mut out[y * w as usize * 4..(y + 1) * w as usize * 4];
        for x in 0..w as usize {
            for c in 0..4 {
                let sum = r0[8 * x + c] as u32
                    + r0[8 * x + 4 + c] as u32
                    + r1[8 * x + c] as u32
                    + r1[8 * x + 4 + c] as u32;
                o[4 * x + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    RgbaImage::from_raw(w, h, out).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_and_dedupes() {
        let mut a = AtlasBuilder::new();
        let img = Arc::new(RgbaImage::from_pixel(
            100,
            50,
            image::Rgba([255, 0, 0, 128]),
        ));
        let t1 = a.add_shared(&img, 2.0).unwrap();
        let t2 = a.add_shared(&img, 2.0).unwrap();
        assert_eq!(t1, t2);
        assert_eq!(t1.size, Vec2::new(50.0, 25.0));
        let t3 = a.add(&RgbaImage::new(10, 10), 1.0).unwrap();
        assert_ne!(t1.uv, t3.uv);
        let levels = a.into_mips();
        assert_eq!(levels.len(), MIP_LEVELS as usize);
        assert_eq!(levels[1][0].width(), PAGE_SIZE / 2);
        // Premultiplied red at alpha 128.
        let (u, v) = (t1.uv[0] * PAGE_SIZE as f32, t1.uv[1] * PAGE_SIZE as f32);
        let p = levels[0][0].get_pixel(u as u32 + 3, v as u32 + 3);
        assert_eq!(p.0, [128, 0, 0, 128]);
    }

    #[test]
    fn oversized_images_fit() {
        let mut a = AtlasBuilder::new();
        let t = a.add(&RgbaImage::new(4000, 100), 2.0).unwrap();
        assert_eq!(t.size, Vec2::new(2000.0, 50.0));
        assert!(t.uv[2] <= 1.0);
    }
}
