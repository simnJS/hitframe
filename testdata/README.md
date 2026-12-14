# Test data

- `replays/sad-depression-lazer.osr` — osu!lazer export (v30000019), simnJS on
  XXXTENTACION - SAD! [Depression] (beatmap 1593361, set 757410), no mod.
  Header: 143x300 39x100 9x50 43 miss, max combo 30, score 162513.
  Lazer statistics: great 143, ok 39, meh 9, miss 43, large_tick_hit 1,
  slider_tail_hit 78/84, ignore_hit 84, ignore_miss 6.
- `maps/*.osu` — the .osu files of the replays above (text, small).
- `cache/` (git-ignored) — full beatmapsets (.osz: audio, background) fetched by
  `scripts/fetch-testdata.sh` from beatmap mirrors. Tests needing them skip
  when missing.
