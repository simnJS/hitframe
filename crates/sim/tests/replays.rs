//! End-to-end checks on real replays from `testdata/`.
//!
//! Each test skips (passes with a message) when its files are missing.

use std::path::{Path, PathBuf};

use osu_sim::{Grade, Judgment, Ruleset, Simulation};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

/// Loads a replay and the map whose file name contains `map_part`.
fn load(replay: &str, map_part: &str) -> Option<(Vec<u8>, osr::Replay)> {
    let dir = testdata();
    let replay_path = dir.join("replays").join(replay);
    let map_path = std::fs::read_dir(dir.join("maps"))
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(map_part))
        })?;
    let replay = std::fs::read(&replay_path).ok()?;
    let map = std::fs::read(&map_path).ok()?;
    let replay = osr::parse(&replay).expect("valid replay");
    assert_eq!(
        format!("{:x}", md5::compute(&map)),
        replay.beatmap_md5,
        "{} is not the replay's beatmap",
        map_path.display()
    );
    Some((map, replay))
}

/// Simulates a stable replay and checks it against the replay header.
fn check_stable(replay: &str, map_part: &str, acronyms: &[&str]) {
    let Some((map, replay)) = load(replay, map_part) else {
        eprintln!("skipping: {replay} test data missing");
        return;
    };
    let sim = Simulation::run(&map, &replay).expect("simulation");
    eprintln!("{}", summary(&sim));
    assert_eq!(sim.ruleset, Ruleset::Stable);
    let mut got: Vec<&str> = sim.mod_acronyms.iter().map(String::as_str).collect();
    let mut want = acronyms.to_vec();
    got.sort_unstable();
    want.sort_unstable();
    assert_eq!(got, want);
    let f = &sim.final_stats;
    assert_eq!(
        (f.n300, f.n100, f.n50, f.nmiss),
        (
            replay.n300 as u32,
            replay.n100 as u32,
            replay.n50 as u32,
            replay.nmiss as u32
        ),
        "hit counts"
    );
    assert_eq!(f.max_combo, replay.max_combo as u32, "max combo");
    assert_eq!(f.score, replay.score as u64, "ScoreV1 score");
    check_invariants(&sim);
}

/// Structural properties every simulation must have.
fn check_invariants(sim: &Simulation) {
    assert_eq!(sim.results.len(), sim.objects.len());
    assert!(sim.events.windows(2).all(|w| w[0].time <= w[1].time));
    assert!(sim.hitsounds.windows(2).all(|w| w[0].time <= w[1].time));
    assert!(sim.stats.windows(2).all(|w| w[0].0 <= w[1].0));
    assert!(sim.pp.windows(2).all(|w| w[0].0 <= w[1].0));
    assert!(sim.frames.windows(2).all(|w| w[0].time <= w[1].time));
    assert_eq!(sim.stats.last().map(|s| s.1), Some(sim.final_stats));
    assert!(sim.final_pp > 0.0 && sim.info.stars > 0.0 && sim.info.max_combo > 0);
    let f = &sim.final_stats;
    assert_eq!(
        (f.n300 + f.n100 + f.n50 + f.nmiss) as usize,
        sim.objects.len(),
        "every object judged once"
    );
    assert!((0.0..=1.0).contains(&f.hp));
    for (o, r) in sim.objects.iter().zip(&sim.results) {
        if let (Some(s), Some(rs)) = (o.slider(), &r.slider) {
            assert_eq!(rs.ticks_hit.len(), s.ticks.len());
            assert_eq!(rs.repeats_hit.len(), s.spans as usize - 1);
            assert_eq!(s.node_samples.len(), s.spans as usize + 1);
            assert!(s.path.len() >= 2);
        }
    }
}

fn count(sim: &Simulation, j: Judgment) -> usize {
    sim.results.iter().filter(|r| r.judgment == j).count()
}

fn summary(sim: &Simulation) -> String {
    let f = &sim.final_stats;
    format!(
        "{}x300 {}x100 {}x50 {}xmiss, combo {}, score {}, acc {:.4}, ticks {}, ends {}, pp {:.2}, stars {:.2}, grade {:?}",
        f.n300,
        f.n100,
        f.n50,
        f.nmiss,
        f.max_combo,
        f.score,
        f.accuracy,
        f.slider_ticks_hit,
        f.slider_ends_hit,
        sim.final_pp,
        sim.info.stars,
        sim.grade
    )
}

#[test]
fn sad_depression_lazer() {
    let Some((map, replay)) = load("sad-depression-lazer.osr", "[Depression]") else {
        eprintln!("skipping: sad-depression test data missing");
        return;
    };
    let start = std::time::Instant::now();
    let sim = Simulation::run(&map, &replay).expect("simulation");
    eprintln!("run took {:?}", start.elapsed());
    eprintln!("{}", summary(&sim));
    assert_eq!(sim.ruleset, Ruleset::Lazer);
    let f = &sim.final_stats;
    assert_eq!((f.n300, f.n100, f.n50, f.nmiss), (143, 39, 9, 43));
    assert_eq!(count(&sim, Judgment::Great), 143);
    assert_eq!(f.max_combo, 30);
    let sliders = sim.objects.iter().filter(|o| o.slider().is_some()).count();
    assert_eq!(sliders, 84);
    assert_eq!(f.slider_ends_hit, 78);
    assert_eq!(f.slider_ticks_hit, 1);
    assert_eq!(f.score, 162513);
    assert_eq!(sim.grade, Grade::C);
    // Timing: one red line at 75 BPM, no kiai.
    assert_eq!(sim.info.timing_points.len(), 1);
    assert_eq!(sim.info.timing_points[0].beat_length, 800.0);
    assert!(sim.info.kiai.is_empty());
    // Strains cover the play in 400 ms sections (no rate mod).
    let g = &sim.info.strains;
    assert_eq!(g.section, 400.0);
    assert!(g.start <= sim.objects[1].start_time);
    let covered = g.start + g.section * g.peaks.len() as f64;
    assert!((covered - sim.last_object_time()).abs() <= 2.0 * g.section);
    assert!(g.peaks.iter().all(|p| p.is_finite() && *p >= 0.0));
    assert!(g.peaks.iter().any(|p| *p > 0.0));
    check_invariants(&sim);
}

#[test]
fn chiisana_hibi_hdhrdtfl_stable() {
    // HR + DT + HD + FL, osu!stable 20200427.
    check_stable(
        "chiisana-hibi-hdhrdtfl-stable.osr",
        "[Ipacyte's Hard]",
        &["HD", "HR", "DT", "FL"],
    );
}

#[test]
fn yoru_no_kodomo_hddt_stable() {
    // DT + HD, osu!stable 20151228 (pre-20190506 slider end handling).
    check_stable(
        "yoru-no-kodomo-hddt-stable.osr",
        "[Shiro's Hollow]",
        &["HD", "DT"],
    );
}

#[test]
fn mythologias_end_hdhr_stable() {
    // HR + HD on a v9 map, osu!stable 20131113.
    check_stable(
        "mythologias-end-hdhr-stable.osr",
        "[Myth0108ia]",
        &["HD", "HR"],
    );
}

#[test]
fn owari_to_hajimari_nomod_stable() {
    // No mod, 25 misses, osu!stable 20200518.
    check_stable(
        "owari-to-hajimari-nomod-stable.osr",
        "[New Beginning!]",
        &[],
    );
}
