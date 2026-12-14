use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use image::{ImageFormat, Rgba, RgbaImage};
use osu_skin::{Skin, SkinIni, Texture};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn encode_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = RgbaImage::from_pixel(w, h, Rgba(rgba));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn encode_jpg(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = RgbaImage::from_pixel(w, h, Rgba([rgb[0], rgb[1], rgb[2], 255]));
    let rgb_img = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut out = Cursor::new(Vec::new());
    rgb_img.write_to(&mut out, ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

fn build_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default();
        for &(name, data) in files {
            zip.start_file(name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    buf.into_inner()
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "osu-skin-test-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn ini_parsing_full_and_junk_tolerant() {
    let raw = "\u{feff}
// Leading comment
junk line without colon
KeyBeforeSection: ignored

[General]
  Name :   My Cool Skin   // inline comment
  Author:  Alice
  Version: latest
  AnimationFramerate: 60
  CursorCentre: 0
  CursorExpand: false
  CursorRotate: 0
  CursorTrailRotate: 1
  HitCircleOverlayAboveNumber: 0
  SliderBallFlip: 1
  AllowSliderBallTint: true
  SpinnerFadePlayfield: 1
  SpinnerNoBlink: 1
  LayeredHitSounds: 0
  UnknownKey: whatever

[Colours]
  Combo1: 10, 20, 30
  Combo2: 40, 50, 60, 255 // 4th alpha component tolerated
  Combo3: not_a_color
  Combo5: 200, 150, 100
  SliderBorder: 12, 34, 56
  SliderTrackOverride: 1, 2, 3
  SliderBall: 4, 5, 6
  SpinnerBackground: 7, 8, 9
  StarBreakAdditive: 100, 101, 102
  InputOverlayText: 250, 251, 252

[Fonts]
  HitCirclePrefix: fonts\\circle
  HitCircleOverlap: -5
  ScorePrefix: fonts/score
  ScoreOverlap: 3
  ComboPrefix: combo\\num
  ComboOverlap: bad_int

[Mania]
  Keys: 4
  Name: should_not_overwrite_general_name
";

    let ini = SkinIni::parse(raw);
    assert_eq!(ini.name, "My Cool Skin");
    assert_eq!(ini.author, "Alice");
    assert!((ini.version - 2.7).abs() < 1e-4);
    assert_eq!(ini.animation_framerate, Some(60.0));
    assert!(!ini.cursor_centre);
    assert!(!ini.cursor_expand);
    assert!(!ini.cursor_rotate);
    assert!(ini.cursor_trail_rotate);
    assert!(!ini.hit_circle_overlay_above_number);
    assert!(ini.slider_ball_flip);
    assert!(ini.allow_slider_ball_tint);
    assert!(ini.spinner_fade_playfield);
    assert!(ini.spinner_no_blink);
    assert!(!ini.layered_hit_sounds);

    assert_eq!(
        ini.combo_colors,
        vec![[10, 20, 30], [40, 50, 60], [200, 150, 100]]
    );
    assert_eq!(ini.slider_border, [12, 34, 56]);
    assert_eq!(ini.slider_track_override, Some([1, 2, 3]));
    assert_eq!(ini.slider_ball, Some([4, 5, 6]));
    assert_eq!(ini.spinner_background, Some([7, 8, 9]));
    assert_eq!(ini.star_break_additive, [100, 101, 102]);
    assert_eq!(ini.input_overlay_text, [250, 251, 252]);

    assert_eq!(ini.hit_circle_prefix, "fonts/circle");
    assert_eq!(ini.hit_circle_overlap, -5);
    assert_eq!(ini.score_prefix, "fonts/score");
    assert_eq!(ini.score_overlap, 3);
    assert_eq!(ini.combo_prefix, "combo/num");
    assert_eq!(ini.combo_overlap, 0); // kept default on bad int
}

#[test]
fn ini_defaults_when_version_absent_and_framerate_negative() {
    let ini = SkinIni::parse(
        "[General]\nName: Minimal\nAnimationFramerate: -1\nHitCircleOverlayAboveNumer: 0\n",
    );
    assert_eq!(ini.name, "Minimal");
    assert!((ini.version - 1.0).abs() < 1e-4);
    assert_eq!(ini.animation_framerate, None);
    assert!(!ini.hit_circle_overlay_above_number);
    assert_eq!(ini.combo_colors, SkinIni::default().combo_colors);
}

#[test]
fn load_osk_zip_in_memory_prefers_2x_and_handles_top_dir_and_broken_files() {
    let png_1x = encode_png(16, 16, [255, 0, 0, 255]);
    let png_2x = encode_png(32, 32, [0, 255, 0, 255]);
    let jpg_1x = encode_jpg(20, 20, [0, 0, 255]);
    let frame0 = encode_png(12, 12, [10, 20, 30, 255]);
    let frame1 = encode_png(12, 12, [40, 50, 60, 255]);
    let sb0 = encode_png(24, 24, [111, 222, 111, 255]);
    let sb1 = encode_png(24, 24, [222, 111, 222, 255]);
    let font_digit = encode_png(10, 14, [255, 255, 255, 255]);
    let fake_wav = b"RIFF\x24\x00\x00\x00WAVEfmt ";
    let fake_ogg = b"OggS_custom_sound";
    let broken_png = b"not a valid png at all";

    let zip_bytes = build_zip(&[
        // Single top-level directory + macOS junk
        ("__MACOSX/MySkin/._hitcircle.png", broken_png),
        ("MySkin/.DS_Store", b"junk"),
        (
            "MySkin/Skin.INI",
            b"[General]\nName: ZipTest\nVersion: 2.5\n[Fonts]\nScorePrefix: fonts/score\n",
        ),
        // Both 1x and @2x -> @2x must win
        ("MySkin/HitCircle.png", &png_1x),
        ("MySkin/HITCIRCLE@2X.PNG", &png_2x),
        // Broken @2x -> must warn and fall back to valid 1x
        ("MySkin/cursor@2x.png", broken_png),
        ("MySkin/cursor.png", &png_1x),
        // Completely broken texture -> skipped, falls back to builtin
        ("MySkin/approachcircle.png", broken_png),
        // JPG texture supported
        ("MySkin/followpoint.jpg", &jpg_1x),
        // Animation frames with dash (`hit300-0..1`) and without dash (`sliderb0..1`)
        ("MySkin/hit300-0.png", &frame0),
        ("MySkin/hit300-1.png", &frame1),
        ("MySkin/sliderb0@2x.png", &sb0),
        ("MySkin/sliderb1@2x.png", &sb1),
        // Subdirectory font texture
        ("MySkin/Fonts/Score-0@2x.png", &font_digit),
        // Sounds: wav wins over ogg for same name
        ("MySkin/Normal-HitNormal.ogg", fake_ogg),
        ("MySkin/normal-hitnormal.wav", fake_wav),
        ("MySkin/custom-click.ogg", fake_ogg),
    ]);

    let skin = Skin::load_zip(Cursor::new(zip_bytes)).expect("load_zip should succeed");
    assert_eq!(skin.ini.name, "ZipTest");
    assert!((skin.ini.version - 2.5).abs() < 1e-4);
    assert_eq!(skin.ini.score_prefix, "fonts/score");
    assert!(skin.fallback.is_some());

    // @2x preference + case-insensitive lookup
    let hc = skin.texture("HITCIRCLE").unwrap();
    assert_eq!((hc.width(), hc.height()), (32, 32));
    assert_eq!(hc.scale, 2.0);
    assert_eq!(hc.image.get_pixel(0, 0).0, [0, 255, 0, 255]);

    // Broken @2x fell back to 1x
    let cur = skin.texture("Cursor").unwrap();
    assert_eq!((cur.width(), cur.height()), (16, 16));
    assert_eq!(cur.scale, 1.0);

    // Broken approachcircle skipped -> falls back to builtin
    let ac = skin.texture("approachcircle").unwrap();
    let builtin = Skin::builtin();
    assert!(Arc::ptr_eq(
        &ac.image,
        &builtin.texture("approachcircle").unwrap().image
    ));

    // JPG decoded
    let fp = skin.texture("followpoint").unwrap();
    assert_eq!((fp.width(), fp.height()), (20, 20));
    assert_eq!(fp.scale, 1.0);

    // Subdirectory font lookup works with both / and \ and mixed case
    assert!(skin.texture("fonts/score-0").is_some());
    assert!(skin.texture("FONTS\\SCORE-0").is_some());

    // Animation frames (dash = true)
    let hit300_frames = skin.animation("HIT300", true);
    assert_eq!(hit300_frames.len(), 2);
    assert_eq!(hit300_frames[0].image.get_pixel(0, 0).0, [10, 20, 30, 255]);
    assert_eq!(hit300_frames[1].image.get_pixel(0, 0).0, [40, 50, 60, 255]);

    // Animation frames (dash = false)
    let sb_frames = skin.animation("SliderB", false);
    assert_eq!(sb_frames.len(), 2);
    assert_eq!(sb_frames[0].scale, 2.0);
    assert_eq!(sb_frames[1].image.get_pixel(0, 0).0, [222, 111, 222, 255]);

    // Unprovided animation falls back to builtin
    let hit100_frames = skin.animation("hit100", true);
    assert_eq!(hit100_frames.len(), 1);
    assert!(Arc::ptr_eq(
        &hit100_frames[0].image,
        &builtin.texture("hit100").unwrap().image
    ));

    // Sounds: wav preferred over ogg, case-insensitive, fallback to builtin
    assert_eq!(skin.sound("NORMAL-HITNORMAL").unwrap(), fake_wav);
    assert_eq!(skin.sound("custom-click").unwrap(), fake_ogg);
    assert!(skin.sound("combobreak").is_some());
}

#[test]
fn load_osk_file_and_folder_from_disk() {
    let dir = unique_temp_dir("disk");
    let png = encode_png(20, 20, [99, 88, 77, 255]);

    // 1. Write a .osk file on disk (files at root)
    let osk_path = dir.join("test.osk");
    let zip_bytes = build_zip(&[
        ("skin.ini", b"[General]\nName: DiskOsk\n"),
        ("hitcircle@2x.png", &png),
    ]);
    fs::write(&osk_path, &zip_bytes).unwrap();

    let from_osk = Skin::load(&osk_path).expect("load .osk file");
    assert_eq!(from_osk.ini.name, "DiskOsk");
    assert_eq!(from_osk.texture("hitcircle").unwrap().scale, 2.0);
    assert!(from_osk.texture("hitcircleoverlay").is_some()); // from builtin fallback

    // 2. Write an extracted folder on disk (with single nested folder)
    let folder = dir.join("extracted");
    let nested = folder.join("InnerSkin");
    fs::create_dir_all(nested.join("fonts")).unwrap();
    fs::write(nested.join("skin.ini"), "[General]\nName: DiskFolder\n").unwrap();
    fs::write(nested.join("hitcircle.png"), &png).unwrap();
    fs::write(nested.join("fonts/score-1@2x.png"), &png).unwrap();

    let from_dir = Skin::load(&folder).expect("load folder skin");
    assert_eq!(from_dir.ini.name, "DiskFolder");
    assert_eq!(from_dir.texture("hitcircle").unwrap().scale, 1.0);
    assert_eq!(from_dir.texture("fonts/score-1").unwrap().scale, 2.0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn animation_frames_stay_within_same_skin() {
    let mut user = Skin::empty();
    user.fallback = Some(Skin::builtin_arc());
    // User defines single `sliderb` (no frames): animation("sliderb", false) must return
    // the user's single `sliderb`, NOT fall back to builtin's `sliderb0`!
    let custom = Texture::new(RgbaImage::from_pixel(8, 8, Rgba([1, 2, 3, 255])), 1.0);
    user.insert_texture("sliderb", custom);

    let frames = user.animation("sliderb", false);
    assert_eq!(frames.len(), 1);
    assert_eq!((frames[0].width(), frames[0].height()), (8, 8));
}

#[test]
fn builtin_is_cached_and_complete_at_2x() {
    let a = Skin::builtin();
    let b = Skin::builtin();

    // Cached via OnceLock: underlying Arc<RgbaImage> and Arc<Vec<u8>> pointers match.
    assert!(Arc::ptr_eq(
        &a.texture("hitcircle").unwrap().image,
        &b.texture("hitcircle").unwrap().image
    ));
    assert!(Arc::ptr_eq(
        a.sounds.get("normal-hitnormal").unwrap(),
        b.sounds.get("normal-hitnormal").unwrap()
    ));
    assert!((a.ini.version - 2.7).abs() < 1e-4);
    assert!(a.fallback.is_none());

    let required_textures = [
        // Gameplay circles & sliders
        "hitcircle",
        "hitcircleoverlay",
        "approachcircle",
        "sliderb",
        "sliderb0",
        "sliderfollowcircle",
        "sliderscorepoint",
        "reversearrow",
        "followpoint",
        // Cursor
        "cursor",
        "cursortrail",
        // Judgments & lighting
        "hit0",
        "hit50",
        "hit100",
        "hit100k",
        "hit300",
        "hit300k",
        "hit300g",
        "lighting",
        // Modern spinner
        "spinner-bottom",
        "spinner-top",
        "spinner-middle",
        "spinner-middle2",
        "spinner-glow",
        "spinner-approachcircle",
        "spinner-rpm",
        "spinner-clear",
        "spinner-spin",
        // Circle numbers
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
        // Score & combo glyphs
        "score-0",
        "score-1",
        "score-2",
        "score-3",
        "score-4",
        "score-5",
        "score-6",
        "score-7",
        "score-8",
        "score-9",
        "score-comma",
        "score-dot",
        "score-percent",
        "score-x",
        // HP bar & input overlay
        "scorebar-bg",
        "scorebar-colour",
        "inputoverlay-key",
        "inputoverlay-background",
        // Mod icons
        "selection-mod-easy",
        "selection-mod-nofail",
        "selection-mod-halftime",
        "selection-mod-hardrock",
        "selection-mod-suddendeath",
        "selection-mod-perfect",
        "selection-mod-doubletime",
        "selection-mod-nightcore",
        "selection-mod-hidden",
        "selection-mod-flashlight",
        "selection-mod-relax",
        "selection-mod-relax2",
        "selection-mod-spunout",
        "selection-mod-autoplay",
        "selection-mod-scorev2",
        "selection-mod-touchdevice",
        "selection-mod-mirror",
        // Ranking grades (tested with uppercase to verify case-insensitive lookup too)
        "ranking-XH",
        "ranking-X",
        "ranking-SH",
        "ranking-S",
        "ranking-A",
        "ranking-B",
        "ranking-C",
        "ranking-D",
    ];

    for name in required_textures {
        let tex = a
            .texture(name)
            .unwrap_or_else(|| panic!("builtin skin missing texture: {name}"));
        assert_eq!(tex.scale, 2.0, "builtin texture {name} must be @2x");
        assert!(tex.width() > 0 && tex.height() > 0);
        // Verify non-blank (at least one visible pixel)
        let has_visible = tex.image.pixels().any(|p| p[3] > 20);
        assert!(
            has_visible,
            "builtin texture {name} is completely transparent"
        );
    }

    // All required built-in sounds are valid, non-clipping 16-bit PCM WAVs
    let required_sounds = [
        "normal-hitnormal",
        "normal-hitwhistle",
        "normal-hitfinish",
        "normal-hitclap",
        "soft-hitnormal",
        "soft-hitwhistle",
        "soft-hitfinish",
        "soft-hitclap",
        "drum-hitnormal",
        "drum-hitwhistle",
        "drum-hitfinish",
        "drum-hitclap",
        "normal-slidertick",
        "soft-slidertick",
        "drum-slidertick",
        "combobreak",
        "spinnerbonus",
    ];

    for name in required_sounds {
        let bytes = a
            .sound(name)
            .unwrap_or_else(|| panic!("builtin skin missing sound: {name}"));
        assert!(bytes.len() > 44, "sound {name} too short for WAV");
        assert_eq!(&bytes[0..4], b"RIFF", "sound {name} missing RIFF header");
        assert_eq!(&bytes[8..12], b"WAVE", "sound {name} missing WAVE header");
        assert_eq!(&bytes[12..16], b"fmt ", "sound {name} missing fmt chunk");
        let audio_fmt = u16::from_le_bytes([bytes[20], bytes[21]]);
        let bits_per_sample = u16::from_le_bytes([bytes[34], bytes[35]]);
        assert_eq!(audio_fmt, 1, "sound {name} must be PCM");
        assert_eq!(bits_per_sample, 16, "sound {name} must be 16-bit");
        assert_eq!(&bytes[36..40], b"data", "sound {name} missing data chunk");
        let data_len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        assert_eq!(bytes.len(), 44 + data_len);

        // Verify audio has signal and does not clip (peak strictly below 32767)
        let mut max_abs = 0i32;
        for &chunk in bytes[44..].as_chunks::<2>().0 {
            let sample = i16::from_le_bytes(chunk) as i32;
            max_abs = max_abs.max(sample.abs());
        }
        assert!(
            max_abs > 1000,
            "sound {name} is near-silent (max {max_abs})"
        );
        assert!(max_abs < 32000, "sound {name} is clipping (max {max_abs})");
    }
}

#[test]
fn only_standard_elements_are_decoded_unless_asked() {
    let png = encode_png(8, 8, [1, 2, 3, 255]);
    let files: &[(&str, &[u8])] = &[
        ("skin.ini", b"[Fonts]\nHitCirclePrefix: sprites/num\n"),
        // osu!standard elements: decoded
        ("hitcircle@2x.png", &png),
        ("hit300-0.png", &png),
        ("sliderb0.png", &png),
        ("cursor.png", &png),
        ("spinner-top.png", &png),
        ("scorebar-bg.png", &png),
        ("score-5.png", &png),
        ("selection-mod-hidden.png", &png),
        ("ranking-s-small.png", &png),
        ("fonts/default-3.png", &png), // sub-folder: judged on the file name
        ("sprites/num-7.png", &png),   // digit font named by skin.ini
        // mania / taiko / catch / menu / other screens: skipped
        ("mania-note1.png", &png),
        ("mania-stage-left@2x.png", &png),
        ("taiko-bigcircle.png", &png),
        ("fruit-apple.png", &png),
        ("lightingL.png", &png),
        ("menu-back-12.png", &png),
        ("play-skip-300.png", &png),
        ("ranking-panel.png", &png),
        ("pause-overlay.png", &png),
        ("mode-mania.png", &png),
        // sounds are never filtered
        ("taiko-normal-hitclap.wav", b"RIFF.......WAVEfmt "),
    ];
    let zip_bytes = build_zip(files);

    let skin = Skin::load_zip(Cursor::new(zip_bytes.clone())).unwrap();
    for kept in [
        "hitcircle",
        "hit300-0",
        "sliderb0",
        "cursor",
        "spinner-top",
        "scorebar-bg",
        "score-5",
        "selection-mod-hidden",
        "ranking-s-small",
        "fonts/default-3",
        "sprites/num-7",
    ] {
        assert!(skin.textures.contains_key(kept), "{kept} should be decoded");
    }
    for skipped in [
        "mania-note1",
        "mania-stage-left",
        "taiko-bigcircle",
        "fruit-apple",
        "lightingl",
        "menu-back-12",
        "play-skip-300",
        "ranking-panel",
        "pause-overlay",
        "mode-mania",
    ] {
        assert!(
            !skin.textures.contains_key(skipped),
            "{skipped} must not be decoded"
        );
    }
    assert!(skin.sounds.contains_key("taiko-normal-hitclap"));

    // `all_elements` decodes everything.
    let all = Skin::load_zip_with(
        Cursor::new(zip_bytes),
        &osu_skin::LoadOptions { all_elements: true },
    )
    .unwrap();
    for name in [
        "mania-note1",
        "taiko-bigcircle",
        "menu-back-12",
        "pause-overlay",
    ] {
        assert!(all.textures.contains_key(name), "{name} with all_elements");
    }
}

#[test]
fn empty_and_junk_placeholder_files_hide_elements_silently() {
    let png_1x = encode_png(16, 16, [255, 0, 0, 255]);
    let zip_bytes = build_zip(&[
        // 0-byte textures hide the element (no fallback to the built-in one)
        ("hit0.png", b""),
        ("hit50@2x.png", b""),
        ("hitcircleoverlay@2x.png", b"x"),
        // empty @2x next to a real 1x: the real one is used
        ("cursor@2x.png", b""),
        ("cursor.png", &png_1x),
        // 0-byte / tiny sounds mute the sound (no fallback to the built-in one)
        ("normal-hitclap.wav", b""),
        ("soft-hitnormal.ogg", b"junk"),
    ]);
    let skin = Skin::load_zip(Cursor::new(zip_bytes)).unwrap();

    for (name, scale) in [("hit0", 1.0), ("hit50", 2.0), ("hitcircleoverlay", 2.0)] {
        let tex = skin
            .textures
            .get(name)
            .unwrap_or_else(|| panic!("{name} kept"));
        assert_eq!((tex.width(), tex.height()), (1, 1), "{name}");
        assert_eq!(tex.scale, scale, "{name}");
        assert_eq!(tex.image.get_pixel(0, 0).0[3], 0, "{name} is transparent");
    }
    let cursor = skin.texture("cursor").unwrap();
    assert_eq!((cursor.width(), cursor.scale), (16, 1.0));

    for name in ["normal-hitclap", "soft-hitnormal"] {
        let wav = skin
            .sounds
            .get(name)
            .unwrap_or_else(|| panic!("{name} kept"));
        assert!(
            wav.starts_with(b"RIFF") && wav.len() < 64,
            "{name} is a silent wav"
        );
    }
}

#[test]
fn baked_builtin_matches_generator() {
    // `assets/builtin.bin` must be regenerated after any change to the
    // generators: `cargo run --release -p osu-skin --example bake_builtin`.
    let generated = osu_skin::internal::generate_builtin();
    let baked = Skin::builtin();
    assert_eq!(generated.textures.len(), baked.textures.len());
    assert_eq!(generated.sounds.len(), baked.sounds.len());
    for (name, tex) in &generated.textures {
        let b = baked
            .textures
            .get(name)
            .unwrap_or_else(|| panic!("baked skin lacks {name}"));
        assert_eq!(
            (tex.width(), tex.height(), tex.scale),
            (b.width(), b.height(), b.scale)
        );
        // Float maths may differ by an ulp across platforms: allow 1 level.
        let worst = tex
            .image
            .as_raw()
            .iter()
            .zip(b.image.as_raw())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(
            worst <= 1,
            "baked {name} is stale (max channel diff {worst})"
        );
    }
    for (name, wav) in &generated.sounds {
        assert_eq!(
            wav.as_slice(),
            baked.sound(name).unwrap(),
            "baked sound {name} is stale"
        );
    }
    assert_eq!(
        generated.textures["sliderb"].image.as_raw(),
        baked.textures["sliderb0"].image.as_raw()
    );
    assert!(osu_skin::internal::baked_blob().starts_with(b"OSKB"));
}
