//! Times the pp part of a `Simulation` on the test replays:
//! `cargo run -p osu-sim --release --example pp_speed [-- <runs>]`
//!
//! For each replay found in `testdata/replays/`, reports the median of
//! `<runs>` (default 7) timings of:
//! - `Simulation::run` as a whole;
//! - the rosu-pp work it does for pp (what `pp.rs` calls): parse the map,
//!   gradual performance over every object (at most 600 evaluations, as the
//!   timeline does), then the strains for the difficulty graph.
use std::path::PathBuf;
use std::time::{Duration, Instant};

use osu_sim::Simulation;
use rosu_pp::any::ScoreState;
use rosu_pp::{Beatmap, Difficulty, GameMods};

const REPLAYS: &[(&str, &str)] = &[
    ("sad-depression-lazer.osr", "[Depression]"),
    ("chiisana-hibi-hdhrdtfl-stable.osr", "[Ipacyte's Hard]"),
    ("yoru-no-kodomo-hddt-stable.osr", "[Shiro's Hollow]"),
    ("mythologias-end-hdhr-stable.osr", "[Myth0108ia]"),
    ("owari-to-hajimari-nomod-stable.osr", "[New Beginning!]"),
];

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

/// The rosu-pp calls `pp::compute` makes, with a plausible score state.
fn rosu_work(osu_file: &[u8], mods: u32, n_objects: usize) -> f64 {
    let map = Beatmap::from_bytes(osu_file).unwrap();
    let diff = Difficulty::new().mods(GameMods::from(mods));
    let mut gradual = diff.clone().gradual_performance(&map);
    let stride = n_objects.div_ceil(600).max(1);
    let mut state = ScoreState::new();
    let mut last = 0.0;
    let mut i = 0;
    while i < n_objects {
        let step = stride.min(n_objects - i);
        state.n300 += step as u32;
        state.max_combo += step as u32;
        match gradual.nth(state.clone(), step - 1) {
            Some(attrs) => last = attrs.pp(),
            None => break,
        }
        i += step;
    }
    let _ = diff.strains(&map);
    last
}

fn main() {
    let runs: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(7);
    let testdata = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    for (replay, map_part) in REPLAYS {
        let Ok(osr) = std::fs::read(testdata.join("replays").join(replay)) else {
            println!("{replay}: missing (run scripts/fetch-testdata.sh)");
            continue;
        };
        let Some(map_path) = std::fs::read_dir(testdata.join("maps"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.to_string_lossy().contains(map_part))
        else {
            println!("{replay}: map missing");
            continue;
        };
        let map = std::fs::read(&map_path).unwrap();
        let r = osr::parse(&osr).unwrap();
        let mut sim_times = Vec::new();
        let mut rosu_times = Vec::new();
        let mut objects = 0;
        let mut pp = 0.0;
        for _ in 0..runs {
            let t = Instant::now();
            let sim = Simulation::run(&map, &r).unwrap();
            sim_times.push(t.elapsed());
            objects = sim.objects.len();
            pp = sim.final_pp;
            let t = Instant::now();
            std::hint::black_box(rosu_work(&map, r.mods.0, objects));
            rosu_times.push(t.elapsed());
        }
        println!(
            "{replay:38} {objects:5} objects  Simulation::run {:>9.2?}  rosu-pp part {:>9.2?}  (final pp {pp:.2})",
            median(sim_times),
            median(rosu_times),
        );
    }
}
