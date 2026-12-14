#!/usr/bin/env bash
# Download the beatmapsets the test replays are played on into testdata/cache/
# (git-ignored), and restore any missing replay / .osu fixture from its pinned
# source (md5-checked). Tests that need absent data skip.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p testdata/cache testdata/replays testdata/maps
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
# fetch_file <url> <out> <md5>: download a fixture if missing, check its md5.
fetch_file() {
  local url=$1 out=$2 md5=$3
  [ -s "$out" ] && return
  if curl -fsSL -m 60 -A "$UA" -o "$out.part" "$url" &&
    [ "$(md5sum "$out.part" | cut -d' ' -f1)" = "$md5" ]; then
    mv "$out.part" "$out"; echo "fetched $out"; return
  fi
  rm -f "$out.part"; echo "could not fetch $out" >&2; return 1
}
CIRCLECORE="https://raw.githubusercontent.com/circleguard/circlecore/acd9bbfd7d5dd427d851973b9dbcb2dd0339210c/tests/resources"
OSRPARSE="https://raw.githubusercontent.com/kszlim/osu-replay-parser/dc47136bb3742b792e944b1be602a2fa525ff7d0/tests/resources"

fetch 757410   # XXXTENTACION - SAD! (Chromoxx) — testdata/replays/sad-depression-lazer.osr

fetch 1147693  # flumpool - Chiisana Hibi — testdata/replays/chiisana-hibi-hdhrdtfl-stable.osr
fetch_file "$CIRCLECORE/legit/legit-6.osr" testdata/replays/chiisana-hibi-hdhrdtfl-stable.osr 2e8bcdddac938576f3b664d32293ead7
fetch_file "https://osu.ppy.sh/osu/2396530" "testdata/maps/flumpool - Chiisana Hibi (TV Size) (Ipas) [Ipacyte's Hard].osu" 21f954f54243d0a1597e940977044c92

fetch 325112   # Roses Epicurean - Yoru no Kodomo tachi — testdata/replays/yoru-no-kodomo-hddt-stable.osr
fetch_file "$CIRCLECORE/legit/legit-2.osr" testdata/replays/yoru-no-kodomo-hddt-stable.osr c6c7bf0e2f706a1e38459c3426a7b456
fetch_file "https://osu.ppy.sh/osu/722238" "testdata/maps/Roses Epicurean - Yoru no Kodomo tachi (CodeS) [Shiro's Hollow].osu" c7f9bc1fea826c0f371db08bc5ebc1cc

fetch 48979    # Hatsune Miku - Mythologia's End — testdata/replays/mythologias-end-hdhr-stable.osr
fetch_file "$OSRPARSE/replay2.osr" testdata/replays/mythologias-end-hdhr-stable.osr a8221bb4860559dea9c29b00bdd114f8
fetch_file "https://osu.ppy.sh/osu/151229" "testdata/maps/Hatsune Miku - Mythologia's End (val0108) [Myth0108ia].osu" e0d805c891bf0e18ecb543435c6625f7

fetch 790045   # Umeboshi Chazuke - Owari to Hajimari no Oto — testdata/replays/owari-to-hajimari-nomod-stable.osr
fetch_file "$CIRCLECORE/legit/legit-8.osr" testdata/replays/owari-to-hajimari-nomod-stable.osr 809abb194a1c64217490b03961ccbc1d
fetch_file "https://osu.ppy.sh/osu/1657917" "testdata/maps/Umeboshi Chazuke - Owari to Hajimari no Oto (Yoshimaro) [New Beginning!].osu" 57c33830a2a365dff830cc4f93db4609

# .osu files of the real scores in testdata/pp/scores.json (pp validation,
# crates/sim/tests/pp_scores.rs), listed as `<beatmap id> <md5>` per line.
mkdir -p testdata/cache/pp/osu
missing=0
while read -r beatmap_id md5; do
  case "$beatmap_id" in ''|'#'*) continue ;; esac
  out="testdata/cache/pp/osu/$beatmap_id.osu"
  [ -s "$out" ] && [ "$(md5sum "$out" | cut -d' ' -f1)" = "$md5" ] && continue
  ok=0
  for url in "https://osu.direct/api/osu/$beatmap_id" "https://catboy.best/osu/$beatmap_id" "https://osu.ppy.sh/osu/$beatmap_id"; do
    if curl -fsSL -m 60 -A "$UA" -o "$out.part" "$url" &&
      [ "$(md5sum "$out.part" | cut -d' ' -f1)" = "$md5" ]; then
      mv "$out.part" "$out"; echo "fetched $out"; ok=1; break
    fi
    sleep 1
  done
  [ "$ok" = 1 ] || { rm -f "$out.part"; echo "could not fetch beatmap $beatmap_id ($md5)" >&2; missing=$((missing + 1)); }
done < testdata/pp/beatmaps.txt
[ "$missing" = 0 ] || { echo "$missing pp beatmap(s) missing" >&2; exit 1; }
