//! rosu-pp (the patched copy in third_party/rosu-pp) against osu!'s own pp and
//! nomod star rating on real ranked osu!standard scores
//! (testdata/pp/scores.json, written by testdata/pp/collect.py).
//!
//! Needs the beatmaps in testdata/cache/pp/osu/, so it is ignored by default:
//!
//! ```sh
//! ./scripts/fetch-testdata.sh
//! cargo test -p osu-sim --release --test pp_scores -- --ignored --nocapture
//! ```
//!
//! osu! stores pp and star ratings as single-precision floats and shows them
//! with 6 significant digits (467.998, 1523.13, 10.3575), so an exact port is
//! off by up to half a unit of the last digit shown. Scores that also carry
//! `csharp` values (osu-tools' PerformanceCalculator on the same inputs, see
//! collect.py `--csharp`) are compared with those, unrounded.

use std::path::{Path, PathBuf};

use rosu_mods::{GameMode, serde::GameModsSeed};
use rosu_pp::{Beatmap, Difficulty, GameMods, Performance};
use serde::de::DeserializeSeed;
use serde_json::Value;

/// Scores whose pp on osu! is not what the current osu! code gives (checked
/// with osu-tools, which agrees with the port on them to the bit). They are
/// still compared with their `csharp` values.
const SITE_PP_GAPS: &[(u64, &str)] = &[
    (
        885_136_212,
        "osu!'s value predates osu!#38164 (Hidden slider fade-in), merged after the July 2026 \
         recalculation; without it the port gives 923.7193 (osu!: 923.72)",
    ),
    (
        2_997_293_950,
        "osu!'s value predates osu!#38164 (Hidden slider fade-in); without it the port gives \
         405.0171 (osu!: 405.017)",
    ),
    (
        1_739_097_045,
        "SS with PF: osu! shows 378.278, osu-tools and the port give 378.2075; no later osu! \
         change reproduces osu!'s value",
    ),
];

/// What the brief asks for.
const MAX_PP_ERROR: f64 = 0.01;
const MAX_STARS_ERROR: f64 = 0.0001;
/// Against osu-tools (unrounded): pp is bit-exact; the star rating may be off
/// by an ulp or two (Rust's `cbrt` is not glibc's).
const MAX_CSHARP_PP_ERROR: f64 = 1e-9;
const MAX_CSHARP_STARS_ERROR: f64 = 1e-12;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn count(score: &Value, key: &str) -> u32 {
    score["statistics"][key]
        .as_u64()
        .map_or(0, |n| u32::try_from(n).unwrap())
}

fn mods(score: &Value) -> GameMods {
    let seed = GameModsSeed::Mode {
        mode: GameMode::Osu,
        deny_unknown_fields: true,
    };
    seed.deserialize(&score["mods"])
        .unwrap_or_else(|e| panic!("score {}: mods: {e}", score["id"]))
        .into()
}

struct Row {
    id: u64,
    pp_error: f64,
    stars_error: f64,
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        f64::midpoint(values[n / 2 - 1], values[n / 2])
    }
}

#[test]
#[ignore = "needs the beatmaps in testdata/cache/pp (./scripts/fetch-testdata.sh)"]
fn real_scores_match_osu() {
    let root = root();
    let text = std::fs::read_to_string(root.join("testdata/pp/scores.json")).unwrap();
    let file: Value = serde_json::from_str(&text).unwrap();
    let scores = file["scores"].as_array().unwrap();
    assert!(scores.len() >= 30, "only {} scores", scores.len());

    let mut rows = Vec::new();
    let mut gap_rows = Vec::new();
    let mut failures = Vec::new();
    println!(
        "{:>11} {:<16} {:<6} {:>10} {:>12} {:>9} {:>8} {:>10} {:>9}  map",
        "score", "mods", "client", "osu! pp", "ours", "pp err", "osu! ★", "ours ★", "★ err"
    );
    for score in scores {
        let id = score["id"].as_u64().unwrap();
        let beatmap_id = score["beatmap_id"].as_u64().unwrap();
        let path = root.join(format!("testdata/cache/pp/osu/{beatmap_id}.osu"));
        let bytes = std::fs::read(&path).unwrap_or_else(|e| {
            panic!("{}: {e} (run ./scripts/fetch-testdata.sh)", path.display())
        });
        assert_eq!(
            format!("{:x}", md5::compute(&bytes)),
            score["checksum"].as_str().unwrap(),
            "{} is not the beatmap of score {id}",
            path.display()
        );
        let map = Beatmap::from_bytes(&bytes).unwrap();

        let lazer = score["lazer"].as_bool().unwrap();
        let mut perf = Performance::new(&map)
            .mods(mods(score))
            .lazer(lazer)
            .n300(count(score, "great"))
            .n100(count(score, "ok"))
            .n50(count(score, "meh"))
            .misses(count(score, "miss"))
            .combo(u32::try_from(score["max_combo"].as_u64().unwrap()).unwrap());
        if lazer {
            perf = perf
                .large_tick_hits(count(score, "large_tick_hit"))
                .small_tick_hits(count(score, "small_tick_hit"))
                .slider_end_hits(count(score, "slider_tail_hit"));
        }
        if let Some(legacy) = score["legacy_total_score"].as_u64() {
            perf = perf.legacy_total_score(u32::try_from(legacy).unwrap());
        }
        let pp = perf.calculate().pp();
        let stars = Difficulty::new().calculate(&map).stars();

        let official_pp = score["pp"].as_f64().unwrap();
        let official_stars = score["stars"].as_f64().unwrap();
        let row = Row {
            id,
            pp_error: (pp - official_pp).abs(),
            stars_error: (stars - official_stars).abs(),
        };
        let mods_text = score["mods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| match m.get("settings") {
                Some(settings) => format!("{}{settings}", m["acronym"].as_str().unwrap()),
                None => m["acronym"].as_str().unwrap().to_owned(),
            })
            .collect::<String>();
        println!(
            "{id:>11} {:<16} {:<6} {official_pp:>10.3} {pp:>12.6} {:>9.6} {official_stars:>8.5} {stars:>10.7} {:>9.7}  {}",
            if mods_text.is_empty() {
                "NM"
            } else {
                &mods_text
            },
            if lazer { "lazer" } else { "stable" },
            row.pp_error,
            row.stars_error,
            score["map"].as_str().unwrap_or("?"),
        );

        let gap = SITE_PP_GAPS.iter().find(|(gap_id, _)| *gap_id == id);
        if let Some((_, why)) = gap {
            println!("{:>11} ^ not compared with osu!'s pp: {why}", "");
            assert!(
                score.get("csharp").is_some(),
                "{id}: an osu! gap needs `csharp` values"
            );
        } else if row.pp_error > MAX_PP_ERROR {
            failures.push(format!("{id}: pp {pp} vs osu! {official_pp}"));
        }
        if row.stars_error > MAX_STARS_ERROR {
            failures.push(format!("{id}: stars {stars} vs osu! {official_stars}"));
        }
        if let Some(csharp) = score.get("csharp") {
            let (c_pp, c_stars) = (
                csharp["pp"].as_f64().unwrap(),
                csharp["stars"].as_f64().unwrap(),
            );
            if (pp - c_pp).abs() > MAX_CSHARP_PP_ERROR {
                failures.push(format!("{id}: pp {pp} vs osu-tools {c_pp}"));
            }
            if (stars - c_stars).abs() > MAX_CSHARP_STARS_ERROR {
                failures.push(format!("{id}: stars {stars} vs osu-tools {c_stars}"));
            }
        }
        if id == 7_781_830_404 {
            // The port's acceptance example (Kuzik, HR, map 5727651).
            assert_eq!(format!("{pp:.3}"), "467.998");
            assert_eq!(format!("{stars:.5}"), "6.98773");
        }
        if gap.is_none() {
            rows.push(row);
        } else {
            gap_rows.push(row);
        }
    }

    let pp_errors: Vec<f64> = rows.iter().map(|r| r.pp_error).collect();
    let stars_errors: Vec<f64> = rows.iter().map(|r| r.stars_error).collect();
    let worst = |key: fn(&Row) -> f64| {
        rows.iter()
            .max_by(|a, b| key(a).total_cmp(&key(b)))
            .map_or(0, |r| r.id)
    };
    println!(
        "{} scores (without the known gaps): pp abs error max {:.6} (score {}) median {:.6}; nomod stars abs error max {:.7} (score {}) median {:.7}",
        rows.len(),
        pp_errors.iter().copied().fold(0.0, f64::max),
        worst(|r| r.pp_error),
        median(pp_errors),
        stars_errors.iter().copied().fold(0.0, f64::max),
        worst(|r| r.stars_error),
        median(stars_errors),
    );
    for r in &gap_rows {
        println!(
            "known gap {}: pp abs error {:.6}, nomod stars abs error {:.7}",
            r.id, r.pp_error, r.stars_error
        );
    }
    assert!(scores.iter().any(|s| s["id"] == 7_781_830_404_u64));
    assert!(
        failures.is_empty(),
        "{} mismatch(es):\n{}",
        failures.len(),
        failures.join("\n")
    );
}
