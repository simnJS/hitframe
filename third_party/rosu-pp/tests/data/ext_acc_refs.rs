// Generated with rosu-pp's `scripts/gen_ext_refs.py` (branch `pp-update`) from
// osu-tools' PerformanceCalculator built against ppy.osu.Game 2026.1204.0; only
// the entries for `resources/2785319.osu` are kept here (the port was checked
// on upstream's 18-map manifest).
// C# refs for non-full-combo lazer plays (o/m/miss > 0, combo < max combo,
// accuracy < 100%) via `dotnet run --no-build -- simulate osu <map> -m <mods>
// --goods --mehs -X --large-tick-misses --slider-tail-misses --combo -j`.
// Consumed by tests/performance.rs::ext_acc_osu.

pub struct ExtAccRef {
    pub mods: u32,
    pub path: &'static str,
    pub n300: u32,
    pub n100: u32,
    pub n50: u32,
    pub misses: u32,
    pub large_tick_hits: u32,
    pub slider_end_hits: u32,
    pub combo: u32,
    pub performance: &'static [(&'static str, Option<&'static str>)],
}

pub const EXT_ACC_REFS: &[ExtAccRef] = &[
    // 2785319.osu NM
    ExtAccRef { mods: 0, path: "resources/2785319.osu", n300: 553, n100: 24, n50: 12, misses: 12, large_tick_hits: 14, slider_end_hits: 282, combo: 448, performance: &[("accuracy", Some("20.590651600547965")), ("aim", Some("78.78840103709764")), ("aim_estimated_slider_breaks", Some("0.0")), ("combo_based_estimated_miss_count", Some("2.0044642857142856")), ("effective_miss_count", Some("12.0")), ("flashlight", Some("0.0")), ("pp", Some("123.73648898321477")), ("reading", Some("0.9389456789225277")), ("score_based_estimated_miss_count", None), ("speed", Some("19.41929313156374")), ("speed_deviation", Some("28.82186567895884")), ("speed_estimated_slider_breaks", Some("0.0"))] },
    // 2785319.osu HR
    ExtAccRef { mods: 16, path: "resources/2785319.osu", n300: 553, n100: 24, n50: 12, misses: 12, large_tick_hits: 14, slider_end_hits: 282, combo: 448, performance: &[("accuracy", Some("33.601912460478815")), ("aim", Some("121.17892174959474")), ("aim_estimated_slider_breaks", Some("0.0")), ("combo_based_estimated_miss_count", Some("2.0044642857142856")), ("effective_miss_count", Some("12.0")), ("flashlight", Some("0.0")), ("pp", Some("186.6913382006837")), ("reading", Some("1.3041039193861286")), ("score_based_estimated_miss_count", None), ("speed", Some("24.12026455164124")), ("speed_deviation", Some("23.789350014851124")), ("speed_estimated_slider_breaks", Some("0.0"))] },
    // 2785319.osu DT
    ExtAccRef { mods: 64, path: "resources/2785319.osu", n300: 553, n100: 24, n50: 12, misses: 12, large_tick_hits: 14, slider_end_hits: 282, combo: 448, performance: &[("accuracy", Some("38.2005435803783")), ("aim", Some("234.61457533550785")), ("aim_estimated_slider_breaks", Some("0.0")), ("combo_based_estimated_miss_count", Some("2.0044642857142856")), ("effective_miss_count", Some("12.0")), ("flashlight", Some("0.0")), ("pp", Some("385.85319168894875")), ("reading", Some("16.36940944750958")), ("score_based_estimated_miss_count", None), ("speed", Some("87.20490040286")), ("speed_deviation", Some("18.280889683632594")), ("speed_estimated_slider_breaks", Some("0.0"))] },
    // 2785319.osu HD
    ExtAccRef { mods: 8, path: "resources/2785319.osu", n300: 553, n100: 24, n50: 12, misses: 12, large_tick_hits: 14, slider_end_hits: 282, combo: 448, performance: &[("accuracy", Some("20.590651600547965")), ("aim", Some("78.78840103709764")), ("aim_estimated_slider_breaks", Some("0.0")), ("combo_based_estimated_miss_count", Some("2.0044642857142856")), ("effective_miss_count", Some("12.0")), ("flashlight", Some("0.0")), ("pp", Some("140.258393643634")), ("reading", Some("20.060429267680707")), ("score_based_estimated_miss_count", None), ("speed", Some("19.41929313156374")), ("speed_deviation", Some("28.82186567895884")), ("speed_estimated_slider_breaks", Some("0.0"))] },
    // 2785319.osu FL
    ExtAccRef { mods: 1024, path: "resources/2785319.osu", n300: 553, n100: 24, n50: 12, misses: 12, large_tick_hits: 14, slider_end_hits: 282, combo: 448, performance: &[("accuracy", Some("20.590651600547965")), ("aim", Some("78.78840103709764")), ("aim_estimated_slider_breaks", Some("0.0")), ("combo_based_estimated_miss_count", Some("2.0044642857142856")), ("effective_miss_count", Some("12.0")), ("flashlight", Some("47.64229212472599")), ("pp", Some("167.6246774773593")), ("reading", Some("0.9389456789225277")), ("score_based_estimated_miss_count", None), ("speed", Some("19.41929313156374")), ("speed_deviation", Some("28.82186567895884")), ("speed_estimated_slider_breaks", Some("0.0"))] },
    // 2785319.osu HD_EZ
    ExtAccRef { mods: 10, path: "resources/2785319.osu", n300: 553, n100: 24, n50: 12, misses: 12, large_tick_hits: 14, slider_end_hits: 282, combo: 448, performance: &[("accuracy", Some("3.3393670263161184")), ("aim", Some("47.69817516162523")), ("aim_estimated_slider_breaks", Some("0.0")), ("combo_based_estimated_miss_count", Some("2.0044642857142856")), ("effective_miss_count", Some("12.0")), ("flashlight", Some("0.0")), ("pp", Some("150.06240007793636")), ("reading", Some("86.00259641973872")), ("score_based_estimated_miss_count", None), ("speed", Some("8.42061332238997")), ("speed_deviation", Some("47.44747066536197")), ("speed_estimated_slider_breaks", Some("0.0"))] },
    // 2785319.osu HD_FL
    ExtAccRef { mods: 1032, path: "resources/2785319.osu", n300: 553, n100: 24, n50: 12, misses: 12, large_tick_hits: 14, slider_end_hits: 282, combo: 448, performance: &[("accuracy", Some("20.590651600547965")), ("aim", Some("78.78840103709764")), ("aim_estimated_slider_breaks", Some("0.0")), ("combo_based_estimated_miss_count", Some("2.0044642857142856")), ("effective_miss_count", Some("12.0")), ("flashlight", Some("59.76284197275895")), ("pp", Some("195.7803550121175")), ("reading", Some("20.060429267680707")), ("score_based_estimated_miss_count", None), ("speed", Some("19.41929313156374")), ("speed_deviation", Some("28.82186567895884")), ("speed_estimated_slider_breaks", Some("0.0"))] },
];
