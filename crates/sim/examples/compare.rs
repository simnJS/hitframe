//! Compares simulated results with replay headers:
//! `cargo run -p osu-sim --example compare -- <map.osu> <replay.osr> [...]`
use osu_sim::Simulation;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for pair in args.chunks(2) {
        let map = std::fs::read(&pair[0]).unwrap();
        let r = osr::parse(&std::fs::read(&pair[1]).unwrap()).unwrap();
        let t = std::time::Instant::now();
        let sim = match Simulation::run(&map, &r) {
            Ok(s) => s,
            Err(e) => {
                println!("{}: error {e:#}", pair[1]);
                continue;
            }
        };
        let el = t.elapsed();
        let f = &sim.final_stats;
        if !r.life_bar.is_empty() {
            let errs: Vec<f64> = r
                .life_bar
                .iter()
                .map(|p| (sim.stats_at(p.time).hp - p.hp as f64).abs())
                .collect();
            let mean = errs.iter().sum::<f64>() / errs.len() as f64;
            let max = errs.iter().cloned().fold(0.0, f64::max);
            println!(
                "  life bar: {} points, |hp diff| mean {mean:.3} max {max:.3}",
                errs.len()
            );
        }
        let (hmin, hmax) = sim.stats.iter().fold((1.0f64, 0.0f64), |(a, b), (_, s)| {
            (a.min(s.hp), b.max(s.hp))
        });
        println!(
            "  hp range {hmin:.3}..{hmax:.3}, {} stats, {} pp points, {} events, {} hitsounds",
            sim.stats.len(),
            sim.pp.len(),
            sim.events.len(),
            sim.hitsounds.len()
        );
        println!(
            "{:30} {:?} {:?}\n  header {}/{}/{}/{} combo {} score {}\n  sim    {}/{}/{}/{} combo {} score {}  pp {:.1} stars {:.2} {:?} ({:?})",
            pair[1].rsplit('/').next().unwrap(),
            sim.ruleset,
            sim.mod_acronyms,
            r.n300,
            r.n100,
            r.n50,
            r.nmiss,
            r.max_combo,
            r.score,
            f.n300,
            f.n100,
            f.n50,
            f.nmiss,
            f.max_combo,
            f.score,
            sim.final_pp,
            sim.info.stars,
            sim.grade,
            el
        );
    }
}
