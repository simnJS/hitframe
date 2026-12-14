# Test data

## Replays

| file | client | player / map | mods | header (300/100/50/miss, combo, score) |
|---|---|---|---|---|
| `replays/sad-depression-lazer.osr` | lazer v30000019 | simnJS — XXXTENTACION - SAD! [Depression] (beatmap 1593361, set 757410) | NM | 143/39/9/43, 30, 162513 |
| `replays/chiisana-hibi-hdhrdtfl-stable.osr` | stable 20200427 | sometimes — flumpool - Chiisana Hibi (TV Size) [Ipacyte's Hard] (beatmap 2396530, set 1147693) | HD HR DT FL | 199/0/0/0, 319, 2262886 |
| `replays/yoru-no-kodomo-hddt-stable.osr` | stable 20151228 | TemaZpro — Roses Epicurean - Yoru no Kodomo tachi [Shiro's Hollow] (beatmap 722238, set 325112) | HD DT | 154/0/0/0, 186, 1083482 |
| `replays/mythologias-end-hdhr-stable.osr` | stable 20131113 | Cookiezi — Hatsune Miku - Mythologia's End [Myth0108ia] (beatmap 151229, set 48979, format v9) | HD HR | 1756/23/4/0, 2368, 113394688 |
| `replays/owari-to-hajimari-nomod-stable.osr` | stable 20200518 | (no name) — Umeboshi Chazuke - Owari to Hajimari no Oto [New Beginning!] (beatmap 1657917, set 790045) | NM | 687/42/9/25, 276, 3483160 |

- `sad-depression-lazer.osr` — own export. Lazer statistics: great 143, ok 39,
  meh 9, miss 43, large_tick_hit 1, slider_tail_hit 78/84, ignore_hit 84,
  ignore_miss 6.
- The stable replays are public test fixtures of other osu! tools, unchanged
  (md5 below), pinned to a commit in `scripts/fetch-testdata.sh`:
  - `chiisana-hibi-…` = `tests/resources/legit/legit-6.osr`,
    `yoru-no-kodomo-…` = `legit/legit-2.osr`,
    `owari-to-hajimari-…` = `legit/legit-8.osr` from
    [circleguard/circlecore](https://github.com/circleguard/circlecore)
    (repository licensed **AGPL-3.0**) — **not committed**: run
    `./scripts/fetch-testdata.sh` to download them (md5-checked); their tests
    skip while they are absent;
  - `mythologias-end-…` = `tests/resources/replay2.osr` from
    [kszlim/osu-replay-parser](https://github.com/kszlim/osu-replay-parser)
    (repository licensed MIT).

`crates/sim/tests/replays.rs` checks that the simulation reproduces every
header exactly (judgement counts, max combo, score) — and, for the lazer
replay, the slider tail / tick statistics.

| md5 | file |
|---|---|
| db0600d20b527ec9f6a8b579bc3e1109 | replays/sad-depression-lazer.osr |
| 2e8bcdddac938576f3b664d32293ead7 | replays/chiisana-hibi-hdhrdtfl-stable.osr |
| c6c7bf0e2f706a1e38459c3426a7b456 | replays/yoru-no-kodomo-hddt-stable.osr |
| a8221bb4860559dea9c29b00bdd114f8 | replays/mythologias-end-hdhr-stable.osr |
| 809abb194a1c64217490b03961ccbc1d | replays/owari-to-hajimari-nomod-stable.osr |

### Other public replays checked (not fixtures)

Run through `cargo run -p osu-sim --release --example compare -- <map> <osr>`
while developing the stable ruleset. Exact: circlecore `legit-3`, `legit-9`,
`cc_corrected_replay1`, `example_replay`. Known small deviations:

- circlecore `legit-11` (NM): 892/43/3/11 vs header 891/43/3/12;
- circlecore `legit-7` (HD HR DT): 665/181/5/0, combo 1107 vs 664/182/5/0, 1106;
- circlecore `legit-1` (HD NC): score 1081182 vs 1081082 (one spinner spin);
- osu-replay-parser `replay.osr` (Cookiezi, NM): score 118075558 vs 118076658
  (one spinner bonus).

Likely causes: stable slider tick times are derived from the lazer slider
model (not a port of stable's own tick placement), sub-pixel circle radius /
follow-circle edge cases, and spinner velocity rounding.

## Maps

`maps/*.osu` — the .osu files of the replays, byte-exact (`*.osu -text` in
`.gitattributes`; their md5 is the replay's beatmap md5, checked by the
tests). Downloaded from `https://osu.ppy.sh/osu/<beatmap id>`.

| md5 | file |
|---|---|
| 78f28c0528a9cff8ffbd8618bd66f2a4 | XXXTENTACION - SAD! (Chromoxx) [Depression].osu |
| 21f954f54243d0a1597e940977044c92 | flumpool - Chiisana Hibi (TV Size) (Ipas) [Ipacyte's Hard].osu |
| c7f9bc1fea826c0f371db08bc5ebc1cc | Roses Epicurean - Yoru no Kodomo tachi (CodeS) [Shiro's Hollow].osu |
| e0d805c891bf0e18ecb543435c6625f7 | Hatsune Miku - Mythologia's End (val0108) [Myth0108ia].osu |
| 57c33830a2a365dff830cc4f93db4609 | Umeboshi Chazuke - Owari to Hajimari no Oto (Yoshimaro) [New Beginning!].osu |

## Cache

`cache/` (git-ignored) — full beatmapsets (.osz: audio, background) fetched by
`scripts/fetch-testdata.sh` from beatmap mirrors. The script also re-downloads
any missing replay / .osu fixture from its pinned source and checks its md5.
Tests needing absent data skip instead of failing.
