//! Pre-baked built-in skin.
//!
//! Generating the 92 `@2x` textures procedurally takes ~0.4 s natively and
//! ~0.9 s in WebAssembly, on every process start. Instead the pixels are baked
//! once into `assets/builtin.bin` (embedded with `include_bytes!`) and only
//! decoded at run time: one LZ4 block per texture, decoded in parallel, ~10 ms.
//!
//! The generators in `builtin.rs` / `sounds.rs` stay the source of truth. After
//! changing them, regenerate the blob with
//! `cargo run --release -p osu-skin --example bake_builtin`
//! (the `baked_builtin_matches_generator` test fails until you do).
//!
//! # Format (little endian)
//! `"OSKB"`, `u32` version, `u32` texture count, then per texture: `u8` name
//! length, name, `u32` width, `u32` height, `u32` compressed length (or
//! `u32::MAX` = alias of an earlier entry whose name follows as `u8` length +
//! bytes), LZ4 block of the `width*height*4` RGBA bytes. Then `u32` sound
//! count, and per sound: name (`u8` length + bytes), `u32` raw length, `u32`
//! compressed length, LZ4 block.

use std::collections::HashMap;
use std::sync::Arc;

use image::RgbaImage;

use crate::par::par_map_init;
use crate::{Skin, Texture};

type Textures = HashMap<String, Texture>;
type Sounds = HashMap<String, Arc<Vec<u8>>>;

const MAGIC: &[u8; 4] = b"OSKB";
const VERSION: u32 = 1;
const ALIAS: u32 = u32::MAX;

/// The baked blob.
pub static BAKED: &[u8] = include_bytes!("../assets/builtin.bin");

/// Serialize the pixels and sounds of `skin` into the blob format.
pub fn bake(skin: &Skin) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());

    let mut names: Vec<&String> = skin.textures.keys().collect();
    names.sort();
    out.extend_from_slice(&(names.len() as u32).to_le_bytes());
    let mut seen: Vec<(&Arc<RgbaImage>, &str)> = Vec::new();
    for name in names {
        let tex = &skin.textures[name];
        assert_eq!(tex.scale, 2.0, "baked textures are all @2x");
        put_name(&mut out, name);
        out.extend_from_slice(&tex.width().to_le_bytes());
        out.extend_from_slice(&tex.height().to_le_bytes());
        if let Some((_, target)) = seen.iter().find(|(img, _)| Arc::ptr_eq(img, &tex.image)) {
            out.extend_from_slice(&ALIAS.to_le_bytes());
            put_name(&mut out, target);
        } else {
            let packed = lz4_flex::block::compress(tex.image.as_raw());
            out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            out.extend_from_slice(&packed);
            seen.push((&tex.image, name));
        }
    }

    let mut names: Vec<&String> = skin.sounds.keys().collect();
    names.sort();
    out.extend_from_slice(&(names.len() as u32).to_le_bytes());
    for name in names {
        let raw = &skin.sounds[name];
        put_name(&mut out, name);
        let packed = lz4_flex::block::compress(raw);
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        out.extend_from_slice(&packed);
    }
    out
}

fn put_name(out: &mut Vec<u8>, name: &str) {
    out.push(u8::try_from(name.len()).expect("short name"));
    out.extend_from_slice(name.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        head
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn name(&mut self) -> &'a str {
        let n = self.take(1)[0] as usize;
        std::str::from_utf8(self.take(n)).expect("utf-8 name")
    }
}

enum TexEntry<'a> {
    Pixels {
        name: &'a str,
        w: u32,
        h: u32,
        packed: &'a [u8],
    },
    Alias {
        name: &'a str,
        target: &'a str,
    },
}

/// Decode a blob produced by [`bake`]: textures and sounds (not the ini).
/// Panics on a corrupt blob (it is embedded at build time).
pub fn unbake(blob: &[u8]) -> (Textures, Sounds) {
    let mut r = Reader(blob);
    assert_eq!(r.take(4), MAGIC, "bad built-in skin blob");
    assert_eq!(r.u32(), VERSION, "bad built-in skin blob version");

    let n = r.u32() as usize;
    let mut entries = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.name();
        let (w, h) = (r.u32(), r.u32());
        let len = r.u32();
        if len == ALIAS {
            entries.push(TexEntry::Alias {
                name,
                target: r.name(),
            });
        } else {
            entries.push(TexEntry::Pixels {
                name,
                w,
                h,
                packed: r.take(len as usize),
            });
        }
    }
    let n = r.u32() as usize;
    let mut sound_entries = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.name();
        let raw_len = r.u32() as usize;
        let len = r.u32() as usize;
        sound_entries.push((name, raw_len, r.take(len)));
    }

    let pixel_entries: Vec<&TexEntry> = entries
        .iter()
        .filter(|e| matches!(e, TexEntry::Pixels { .. }))
        .collect();
    let decoded: Vec<(&str, Texture)> = par_map_init(
        &pixel_entries,
        || (),
        |_, e| {
            let TexEntry::Pixels { name, w, h, packed } = e else {
                unreachable!()
            };
            let raw = lz4_flex::block::decompress(packed, *w as usize * *h as usize * 4)
                .expect("valid built-in texture");
            let img = RgbaImage::from_raw(*w, *h, raw).expect("texture size");
            (*name, Texture::new(img, 2.0))
        },
    );
    let mut textures: HashMap<String, Texture> = decoded
        .into_iter()
        .map(|(name, tex)| (name.to_string(), tex))
        .collect();
    for e in &entries {
        if let TexEntry::Alias { name, target } = e {
            let tex = textures[*target].clone();
            textures.insert(name.to_string(), tex);
        }
    }

    let sounds = par_map_init(
        &sound_entries,
        || (),
        |_, (name, raw_len, packed)| {
            let raw = lz4_flex::block::decompress(packed, *raw_len).expect("valid built-in sound");
            (name.to_string(), Arc::new(raw))
        },
    )
    .into_iter()
    .collect();
    (textures, sounds)
}
