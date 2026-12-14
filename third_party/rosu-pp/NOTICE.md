# Patched rosu-pp 4.0.1

This is [rosu-pp](https://github.com/MaxOhn/rosu-pp) 4.0.1 by MaxOhn (MIT, see
`LICENSE`), vendored with osu!'s July 2026 star rating and pp update ported
into its **osu!standard** difficulty and performance calculation. The root
`Cargo.toml` uses it in place of the crates.io release through
`[patch.crates-io]`. The commit that added the vendored copy holds 4.0.1
unchanged, so `git diff` against it shows every change.

## Where the osu!standard code comes from

1. **rosu-pp's unreleased `pp-update` branch** at `072ed25` (2026-09-22) is
   the base for `src/` and the upstream tests. It ports osu!'s 2026 Q2 SR & PP
   release (ppy/osu#37850: the new aim, speed and reading skills, harmonic and
   variable-length strain skills) and the fixes #38253, #38219 and #38200.
2. **Changes ported here from ppy/osu `master`** (`1f25c1647e`, 2026-12-14),
   which `pp-update` did not have:
   - #38211: `GetCurrentStrainPeaks` adds the current section as the last
     peak without the length-based eviction
     (`any/difficulty/skills/variable_length_strain_skill.rs`).
   - #38199: `DiffUtils.Logistic` in the aim skill's difficult slider count and
     the speed skill's relevant object count.
   - #38164 (in `OsuModHidden`, outside the Difficulty folder): with Hidden,
     sliders keep their default fade-in (`osu/difficulty/object.rs`).
   - #38754: legacy-score paths need `legacy_total_score > 0`, not just a value.
   - #38844: object positions are clamped to [0, 512] while parsing, only for
     osu!standard maps (`model/beatmap/decode.rs`).
   - #39172: `DifficultyPeppyStars` uses a `float` object/drain ratio, a
     `double` sum and rounds half to even (`util/ruleset_ext.rs`).
   - #32634 (2025): sliders count for accuracy pp under ScoreV2. rosu-pp never
     had it.
3. **Fixes to `pp-update`**, found by comparing with osu-tools on real scores:
   - The reading pp miss penalty uses `effectiveMissCount +
     aimEstimatedSliderBreaks`, as in #37850. `pp-update` left out the slider
     breaks, which put classic scores with misses up to 47 pp off.
   - `OsuLegacyScoreMissCalculator`: the full-combo threshold is
     `maxCombo - min(4 + portion * sliders, sliders)`. In `pp-update` the
     `min` was in the wrong place.
   - Magnetised and Deflate (also wrong in 4.0.1): an unset setting uses osu!'s
     default (0.5 and 2), and the value is read through `f32` because osu!
     stores it as a `float`.

Checked with no numeric effect: #38982, #39231, #39249, #38226, #34350 and
9469cab82c.

## Other modes

Taiko, catch and mania only have the mechanical changes the new skill
infrastructure needs. The catch movement evaluator is kept at 4.0.1:
`pp-update`'s catch change is not part of this update. Their results are
identical to crates.io rosu-pp 4.0.1, bit for bit, over all 46 maps in
`resources/` and the repository's `testdata/maps`, in their own mode and as
converts. This covers difficulty, performance and gradual calculation with
the mods NM, HD, HR, DT, EZ, HT, FL, HD+DT and HD+EZ (873 cases).

## API

The public API is a superset of 4.0.1:
- `OsuDifficultyAttributes` adds `reading` and `reading_difficult_note_count`.
- `OsuPerformanceAttributes` adds `pp_reading`.
- `osu::performance` re-exports `PERFORMANCE_NORM_EXPONENT`.
- `OsuStrains` adds `reading`.

`OsuStrains` keeps 4.0.1's shape: one value per 400 ms section, in
chronological order, with the first section ending at the first multiple of
400 ms after the first difficulty object. Aim, speed and reading are no
longer sectioned strain skills, so their value is the highest object
difficulty in the section, and 0 for empty sections. Flashlight stays a
strain skill.

## Precision

osu! runs on .NET, which calls glibc's `pow`, `exp`, `log` and `cbrt`.
Rust's `f64::cbrt` is compiler-builtins' own correctly rounded `cbrt`, even
through `extern "C"`. Only the star rating uses `cbrt`, so it can differ from
osu! by up to 2 ulps. Every other attribute and all pp values are bit-exact.

## Verification

- `tests/`: upstream's osu! tests, with references regenerated from osu-tools'
  PerformanceCalculator (built on ppy.osu.Game 2026.1204.0). `pp-update`'s
  references came from an older osu!.
  - The port was checked on upstream's 18-map manifest × 7 mod combinations;
    `data/` keeps the entries of `resources/2785319.osu`.
  - `data/ext_classic_refs.rs` adds classic (stable) scores with misses, with
    and without a legacy total score.
- `crates/sim/tests/pp_scores.rs` (repository root; ignored test, needs
  `scripts/fetch-testdata.sh`) compares 50 real ranked scores with osu!'s
  pp and star ratings, and with osu-tools on the same inputs. The port and
  osu-tools agree to the bit on all 50 pp values.
