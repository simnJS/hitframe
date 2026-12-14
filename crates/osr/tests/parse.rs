use std::path::PathBuf;

fn testdata(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata").join(rel)
}

#[test]
fn parses_lazer_export() {
    let bytes = std::fs::read(testdata("replays/sad-depression-lazer.osr")).unwrap();
    let r = osr::parse(&bytes).unwrap();
    assert_eq!(r.mode, osr::GameMode::Osu);
    assert!(r.is_lazer());
    assert_eq!(r.beatmap_md5, "78f28c0528a9cff8ffbd8618bd66f2a4");
    assert_eq!(r.player_name, "simnJS");
    assert!(r.frames.len() > 1000, "frames: {}", r.frames.len());
    // Frame times are absolute and (almost) non-decreasing.
    let last = r.frames.last().unwrap().time;
    assert!(last > 60_000.0, "last frame at {last}");
    eprintln!(
        "{} v{} {}x300 {}x100 {}x50 {}xmiss combo {} score {} mods {} frames {} lazer {:?}",
        r.player_name, r.version, r.n300, r.n100, r.n50, r.nmiss, r.max_combo, r.score,
        r.mods, r.frames.len(), r.lazer
    );
}
