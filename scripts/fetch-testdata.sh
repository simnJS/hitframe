#!/usr/bin/env bash
# Download the beatmapsets the test replays are played on into testdata/cache/
# (git-ignored). Tests that need them skip when they are absent.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p testdata/cache
UA="osu-replay-renderer/0.1"
fetch() {
  local set_id=$1
  local out="testdata/cache/$set_id.osz"
  [ -s "$out" ] && return
  for url in "https://osu.direct/api/d/$set_id" "https://api.nerinyan.moe/d/$set_id" "https://catboy.best/d/$set_id"; do
    if curl -fsSL -m 120 -A "$UA" -o "$out.part" "$url" && unzip -tq "$out.part" >/dev/null 2>&1; then
      mv "$out.part" "$out"; echo "fetched $out"; return
    fi
  done
  rm -f "$out.part"; echo "could not fetch set $set_id" >&2; return 1
}
fetch 757410   # XXXTENTACION - SAD! (Chromoxx) — testdata/replays/sad-depression-lazer.osr
