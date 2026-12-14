//! Write PNG snapshots for visual checks.
//!
//! ```text
//! cargo run --release -p osu-renderer --example snapshots -- [WIDTHxHEIGHT] [--skin SKIN.osk|DIR] [--only custom]
//! ```
//! Renders the synthetic demo play (see `osu_renderer::demo`) at a few key
//! instants with the demo skin, osu-skin's built-in skin and, when given, a
//! real skin; plus Hidden / Flashlight variants. Then every customisation
//! option turned on, one at a time and all together, on the real SAD! replay
//! (`testdata/replays/sad-depression-lazer.osr`, map and background from
//! `testdata/cache/757410.osz`, see `scripts/fetch-testdata.sh`) with the
//! built-in skin: `custom-*.png`. Output: `target/snapshots/`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use osu_renderer::{HudSettings, RenderSettings, Renderer, demo};
use osu_sim::{EventKind, Mods, Simulation};
use osu_skin::{RgbaImage, Skin};

fn main() -> anyhow::Result<()> {
    let mut size = (1920, 1080);
    let mut skin_path = None;
    let mut only_custom = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--skin" {
            skin_path = args.next().map(PathBuf::from);
        } else if a == "--only" {
            only_custom = args.next().as_deref() == Some("custom");
        } else if let Some((w, h)) = a.split_once('x') {
            size = (w.parse()?, h.parse()?);
        }
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/snapshots");
    std::fs::create_dir_all(&out)?;
    if !only_custom {
        demo_snapshots(&out, size, skin_path.as_deref())?;
    }
    customisation_snapshots(&out, size)
}

fn demo_snapshots(out: &Path, size: (u32, u32), skin_path: Option<&Path>) -> anyhow::Result<()> {
    let mut skins: Vec<(&str, Arc<Skin>)> = vec![
        ("demo", Arc::new(demo::skin())),
        ("builtin", Skin::builtin_arc()),
    ];
    if let Some(p) = skin_path {
        let mut s = Skin::load(p)?;
        if s.fallback.is_none() {
            s.fallback = Some(Skin::builtin_arc());
        }
        skins.push(("custom", Arc::new(s)));
    }
    let variants: [(&str, Mods); 3] = [
        ("nomod", Mods::default()),
        ("hd", Mods(Mods::HIDDEN)),
        ("fl", Mods(Mods::FLASHLIGHT | Mods::HIDDEN)),
    ];
    for (skin_name, skin) in &skins {
        for (mods_name, mods) in variants {
            let sim = Arc::new(demo::simulation_with_mods(mods));
            let settings = RenderSettings {
                width: size.0,
                height: size.1,
                player_name: Some("demo player".into()),
                ..Default::default()
            };
            let bg = demo::background(1600, 900);
            let mut r = Renderer::new(sim.clone(), skin.clone(), Some(bg), settings)?;
            if mods_name == "nomod" && *skin_name == "demo" {
                println!("GPU: {:?}", r.gpu_info());
            }
            for (label, t) in demo::key_instants(&sim) {
                let extra = mods_name != "nomod";
                if extra
                    && !matches!(
                        label,
                        "circles" | "slider-snaking" | "slider-repeat-mid-follow"
                    )
                {
                    continue;
                }
                let path = out.join(format!("{skin_name}-{mods_name}-{label}.png"));
                r.render_image(t)?.save(&path)?;
                println!("{}", path.display());
            }
        }
    }
    Ok(())
}

/// The SAD! map (.osu bytes) and its background, from the cached .osz.
fn sad_map() -> Option<(Vec<u8>, Option<RgbaImage>)> {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let osz = std::fs::File::open(data.join("cache/757410.osz")).ok()?;
    let mut zip = zip::ZipArchive::new(osz).ok()?;
    let mut read = |pred: &dyn Fn(&str) -> bool| -> Option<Vec<u8>> {
        let name = zip
            .file_names()
            .filter_map(|n| n.ok())
            .find(|n| pred(n))?
            .into_owned();
        let mut buf = Vec::new();
        zip.by_name(&name).ok()?.read_to_end(&mut buf).ok()?;
        Some(buf)
    };
    let map = read(&|n| n.ends_with("[Depression].osu"))?;
    let text = String::from_utf8_lossy(&map).into_owned();
    let bg_name = text
        .lines()
        .find(|l| l.starts_with("0,0,\""))
        .and_then(|l| l.split('"').nth(1))
        .map(str::to_string);
    let bg = bg_name
        .and_then(|b| read(&|n| n.eq_ignore_ascii_case(&b)))
        .and_then(|b| image::load_from_memory(&b).ok())
        .map(|i| i.to_rgba8());
    Some((map, bg))
}

/// Every customisation option on the SAD! replay with the built-in skin.
fn customisation_snapshots(out: &Path, size: (u32, u32)) -> anyhow::Result<()> {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let (Some((map, bg)), Ok(replay)) = (
        sad_map(),
        std::fs::read(data.join("replays/sad-depression-lazer.osr")),
    ) else {
        println!("skipping customisation snapshots: run ./scripts/fetch-testdata.sh");
        return Ok(());
    };
    let replay = osr::parse(&replay)?;
    let mut sim = Simulation::run(&map, &replay)?;
    // SAD! has no kiai section: mark one (from the 60th object to the 90th)
    // so the kiai effects show up.
    let (k0, k1) = (sim.objects[60].start_time, sim.objects[90].start_time);
    sim.info.kiai = vec![(k0, k1)];
    let sim = Arc::new(sim);
    let skin = Skin::builtin_arc();

    // Instants.
    let o = &sim.objects;
    let slider_mid = o
        .iter()
        .skip(40)
        .find(|h| {
            h.slider()
                .is_some_and(|s| s.spans == 1 && h.end_time - h.start_time > 300.0)
        })
        .map(|h| (h.start_time + h.end_time) / 2.0)
        .unwrap_or(o[40].start_time);
    let busy = o[48].start_time - 120.0;
    // A slider halfway through snaking in (over the first third of its approach).
    let appearing = o
        .iter()
        .skip(50)
        .find(|h| h.slider().is_some())
        .map(|h| h.start_time - sim.difficulty.preempt * (1.0 - 1.0 / 6.0))
        .unwrap_or(busy);
    let hit = sim
        .results
        .iter()
        .skip(30)
        .find_map(|r| r.hit_time)
        .unwrap_or(busy)
        + 150.0;
    let kiai_beat = sim
        .info
        .beat_at(k0 + 2000.0)
        .map(|(b, _, _)| b + 30.0)
        .unwrap_or(k0);
    let slider_break = sim
        .events
        .iter()
        .find(|e| {
            matches!(
                e.kind,
                EventKind::SliderTick { hit: false } | EventKind::SliderEnd { hit: false }
            ) && sim.stats_at(e.time - 0.001).combo > 0
                && sim.stats_at(e.time).combo == 0
        })
        .map(|e| e.time + 250.0);
    let in_break = sim.info.breaks.first().map(|b| (b.0 + b.1) / 2.0);
    println!(
        "SAD!: busy {busy:.0}, slider {slider_mid:.0}, hit {hit:.0}, kiai beat {kiai_beat:.0}, slider break {slider_break:?}, break {in_break:?}"
    );

    let base = RenderSettings {
        width: size.0,
        height: size.1,
        player_name: Some(replay.player_name.clone()),
        ..Default::default()
    };
    let all_on = RenderSettings {
        break_dim: 0.2,
        background_blur: 0.6,
        background_parallax: true,
        kiai_flash: true,
        cursor_trail_length: 2.5,
        cursor_trail_glow: true,
        cursor_rainbow: true,
        cursor_ripples: true,
        cursor_scale_to_cs: true,
        skin_cursor: false,
        slider_snaking_in: false,
        slider_snaking_out: true,
        approach_circles: false,
        combo_numbers: false,
        hit_lighting: true,
        objects_rainbow: true,
        objects_flash_to_beat: true,
        show_slider_breaks: true,
        combo_colors: vec![[255, 90, 90], [90, 200, 255]],
        playfield_scale: 0.85,
        playfield_borders: true,
        hud_scale: 0.8,
        motion_blur: 6,
        results_screen_s: 6.0,
        hud: HudSettings {
            unstable_rate: true,
            strain_graph: true,
            aim_error_meter: true,
            ..Default::default()
        },
        ..base.clone()
    };
    type Tweak = fn(&mut RenderSettings);
    let mut shots: Vec<(&str, Tweak, Vec<f64>)> = vec![
        ("default", |_| {}, vec![busy, slider_mid, appearing]),
        ("background-blur", |s| s.background_blur = 1.0, vec![busy]),
        (
            "background-parallax",
            |s| s.background_parallax = true,
            vec![busy],
        ),
        ("kiai-flash", |s| s.kiai_flash = true, vec![kiai_beat]),
        (
            "cursor-trail-length-4",
            |s| s.cursor_trail_length = 4.0,
            vec![busy],
        ),
        (
            "cursor-trail-glow",
            |s| s.cursor_trail_glow = true,
            vec![busy],
        ),
        ("cursor-rainbow", |s| s.cursor_rainbow = true, vec![busy]),
        ("cursor-ripples", |s| s.cursor_ripples = true, vec![hit]),
        (
            "cursor-scale-to-cs",
            |s| s.cursor_scale_to_cs = true,
            vec![busy],
        ),
        (
            "snaking-in-off",
            |s| s.slider_snaking_in = false,
            vec![appearing],
        ),
        (
            "snaking-out",
            |s| s.slider_snaking_out = true,
            vec![slider_mid],
        ),
        (
            "approach-circles-off",
            |s| s.approach_circles = false,
            vec![busy],
        ),
        ("combo-numbers-off", |s| s.combo_numbers = false, vec![busy]),
        ("hit-lighting", |s| s.hit_lighting = true, vec![hit]),
        ("objects-rainbow", |s| s.objects_rainbow = true, vec![busy]),
        (
            "objects-flash-to-beat",
            |s| s.objects_flash_to_beat = true,
            vec![kiai_beat],
        ),
        (
            "combo-colors",
            |s| s.combo_colors = vec![[255, 60, 60], [60, 255, 120], [80, 120, 255]],
            vec![busy],
        ),
        (
            "playfield-scale-0.6",
            |s| s.playfield_scale = 0.6,
            vec![busy],
        ),
        (
            "playfield-borders",
            |s| s.playfield_borders = true,
            vec![busy],
        ),
        ("hud-scale-1.6", |s| s.hud_scale = 1.6, vec![busy]),
        ("hud-scale-0.6", |s| s.hud_scale = 0.6, vec![busy]),
        (
            "motion-blur-8",
            |s| s.motion_blur = 8,
            vec![busy, slider_mid],
        ),
        (
            "hud-unstable-rate-off",
            |s| s.hud.unstable_rate = false,
            vec![busy],
        ),
        (
            "hud-strain-graph",
            |s| s.hud.strain_graph = true,
            vec![busy],
        ),
        (
            "hud-aim-error-meter",
            |s| s.hud.aim_error_meter = true,
            vec![busy],
        ),
    ];
    if let Some(t) = slider_break {
        shots.push((
            "show-slider-breaks",
            |s| s.show_slider_breaks = true,
            vec![t],
        ));
    }
    if let Some(t) = in_break {
        shots.push(("break-dim-0", |s| s.break_dim = 0.0, vec![t]));
    }
    let render = |name: &str, settings: RenderSettings, times: &[f64]| -> anyhow::Result<()> {
        let mut r = Renderer::new(sim.clone(), skin.clone(), bg.clone(), settings)?;
        for (i, t) in times.iter().enumerate() {
            let path = out.join(format!("custom-{name}-{i}.png"));
            r.render_image(*t)?.save(&path)?;
            println!("{}", path.display());
        }
        Ok(())
    };
    for (name, tweak, times) in shots {
        let mut s = base.clone();
        tweak(&mut s);
        render(name, s, &times)?;
    }
    // The built-in cursor on another skin (the demo skin's cursor differs).
    let mut r = Renderer::new(
        sim.clone(),
        Arc::new(demo::skin()),
        bg.clone(),
        RenderSettings {
            skin_cursor: false,
            ..base.clone()
        },
    )?;
    let path = out.join("custom-skin-cursor-off-demo-skin-0.png");
    r.render_image(busy)?.save(&path)?;
    println!("{}", path.display());

    // Slider breaks: SAD! has none (no slider ticks, and lazer keeps the
    // combo on a missed tail), so show them on the demo play, whose long
    // slider is let go early.
    let demo_sim = Arc::new(demo::simulation());
    let first_miss = demo_sim
        .events
        .iter()
        .find(|e| e.kind == EventKind::SliderTick { hit: false })
        .map(|e| e.time)
        .expect("a missed slider tick in the demo play");
    let mut r = Renderer::new(
        demo_sim.clone(),
        skin.clone(),
        Some(demo::background(1600, 900)),
        RenderSettings {
            show_slider_breaks: true,
            ..base.clone()
        },
    )?;
    let path = out.join("custom-show-slider-breaks-demo-0.png");
    r.render_image(first_miss + 250.0)?.save(&path)?;
    println!("{}", path.display());
    // Break dim: SAD! has no break either; the demo play has one.
    if in_break.is_none() {
        let t = demo_sim.info.breaks[0].0 + 1500.0;
        let mut r = Renderer::new(
            demo_sim.clone(),
            skin.clone(),
            Some(demo::background(1600, 900)),
            RenderSettings {
                break_dim: 0.0,
                ..base.clone()
            },
        )?;
        let path = out.join("custom-break-dim-0-demo-0.png");
        r.render_image(t)?.save(&path)?;
        println!("{}", path.display());
    }

    // Results screen, and everything at once.
    let results = RenderSettings {
        results_screen_s: 5.0,
        ..base.clone()
    };
    let probe = Renderer::new(sim.clone(), skin.clone(), None, results.clone())?;
    let range = probe.results_screen().expect("results screen");
    drop(probe);
    println!("results screen: {range:?}");
    let fade = range.start + 150.0;
    let shown = range.start + 2000.0;
    render("results-screen", results, &[fade, shown])?;
    let mut times = vec![busy, slider_mid, hit, kiai_beat, shown];
    times.extend(slider_break);
    render("all-on", all_on, &times)?;
    Ok(())
}
