//! Debug dump: `cargo run -p osu-sim --example simdump -- <map.osu> <replay.osr>`
use osu_sim::{EventKind, Simulation};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let map = std::fs::read(&args[1]).unwrap();
    let replay = osr::parse(&std::fs::read(&args[2]).unwrap()).unwrap();
    let sim = Simulation::run(&map, &replay).unwrap();
    if args.len() > 3 && args[3] == "border" {
        let d = sim.difficulty;
        for (i, (o, r)) in sim.objects.iter().zip(&sim.results).enumerate() {
            if let Some(t) = r.hit_time {
                let c = sim.cursor_at(t);
                let dist = c.pos.distance(o.pos) / d.radius;
                let err = r.hit_error.unwrap_or(0.0).abs();
                if dist > 0.93 || err > d.window_50 - 3.0 {
                    println!(
                        "#{i} t={} err={:?} dist/r={:.3} {:?}",
                        o.start_time, r.hit_error, dist, r.judgment
                    );
                }
            }
            if o.is_spinner() {
                println!(
                    "#{i} spinner {:?} {:?}",
                    r.judgment,
                    r.spinner
                        .as_ref()
                        .map(|s| (s.spins_required, s.spins, s.bonus_spins))
                );
            }
        }
        return;
    }
    if args.len() > 3 && args[3] == "stails" {
        // Stable: slider end judged at the legacy last tick; show tracking margins.
        let r = sim.difficulty.radius * 2.4;
        for e in &sim.events {
            if let EventKind::SliderEnd { hit } = e.kind {
                let o = &sim.objects[e.object];
                let s = o.slider().unwrap();
                let c = sim.cursor_at(e.time);
                let ball = s.ball_position(o.start_time, e.time);
                let res = &sim.results[e.object];
                let track_end = res
                    .slider
                    .as_ref()
                    .and_then(|s| s.tracking.last())
                    .map(|t| t.1)
                    .unwrap_or(0.0);
                let margin = c.pos.distance(ball) / r;
                if margin > 0.9 || (track_end - e.time).abs() < 20.0 || !hit {
                    println!(
                        "obj {:4} end {:7.0} judged {:8.1} hit {} dist/2.4r {:.3} keys {:?} track_end {} {:?}",
                        e.object, o.end_time, e.time, hit, margin, c.keys, track_end, res.judgment
                    );
                }
            }
        }
        return;
    }
    if args.len() > 3 && args[3] == "tails" {
        let r = sim.difficulty.radius * 2.4;
        for e in &sim.events {
            if let EventKind::SliderEnd { hit } = e.kind {
                let o = &sim.objects[e.object];
                let s = o.slider().unwrap();
                let c = sim.cursor_at(e.time);
                let ball = s.ball_position(o.start_time, e.time);
                println!(
                    "obj {:3} end {:7.0} judged {:8.1} off {:6.1} hit {} dist/2.4r {:.3} keys {:?}",
                    e.object,
                    o.end_time,
                    e.time,
                    e.time - o.end_time,
                    hit,
                    c.pos.distance(ball) / r,
                    c.keys
                );
            }
        }
        return;
    }
    for (i, (o, r)) in sim.objects.iter().zip(&sim.results).enumerate() {
        let kind = if o.is_circle() {
            "circle"
        } else if o.is_spinner() {
            "spinner"
        } else {
            "slider"
        };
        let mut line = format!(
            "#{i:3} {kind:7} t={:7.0}..{:7.0} pos=({:5.1},{:5.1}) {:?} at {:7.0} hit={:?}",
            o.start_time, o.end_time, o.pos.x, o.pos.y, r.judgment, r.judged_at, r.hit_error
        );
        if let Some(s) = &r.slider {
            line += &format!(
                " end={} ticks={:?} rep={:?} track={:?}",
                s.end_hit, s.ticks_hit, s.repeats_hit, s.tracking
            );
        }
        println!("{line}");
    }
    if args.len() > 3 {
        for e in &sim.events {
            if matches!(e.kind, EventKind::SliderEnd { .. }) {
                println!("{:8.1} obj {} {:?}", e.time, e.object, e.kind);
            }
        }
    }
}

#[allow(dead_code)]
fn unused() {}
