#!/usr/bin/env python3
"""Collect real osu!standard ranked scores and their official pp.

Writes `scores.json` (score inputs + osu!'s pp and nomod star rating) and
`beatmaps.txt` (`<beatmap id> <md5>` per line, read by
`scripts/fetch-testdata.sh`) next to this file. Consumed by
`crates/sim/tests/pp_scores.rs`.

Only public pages are used, no API key: global rankings, users' best scores,
beatmap leaderboards and the score pages (`<script id="json-show">`). Every
response is cached under `testdata/cache/pp/http/`; osu.ppy.sh is queried at
most once per second with User-Agent `osu-replay-renderer/0.1`.

Usage:
    python3 -I testdata/pp/collect.py [--count N]    # pick the scores
    ./scripts/fetch-testdata.sh                       # download their beatmaps
    python3 -I testdata/pp/collect.py --csharp CMD   # add osu-tools' values
"""

import argparse
import hashlib
import json
import re
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
CACHE = ROOT / "testdata" / "cache" / "pp" / "http"
UA = "osu-replay-renderer/0.1"

# Scores that must be part of the set (the acceptance example of the port).
REQUIRED_SCORES = [
    7781830404,
    # FL (rare in the scanned players: found by scanning more ranking pages)
    7735225851, 885136212, 6670740587,
]
# Global ranking pages (50 players each, page 200 is about rank 10 000) to draw
# players of different levels from, in this order.
RANKING_PAGES = [1, 200, 20, 120, 4, 60, 160, 40, 90, 10, 180, 140, 2, 100, 30]
PLAYERS_PER_PAGE = 4
# Players are scanned until the pool has all of these (or the pages run out).
WANTED = {
    "client:stable", "client:lazer", "client:lazer-CL",
    "mod:NM", "mod:HD", "mod:HR", "mod:DT", "mod:NC", "mod:HT", "mod:EZ", "mod:FL",
    "result:fc", "result:miss", "result:sliderbreak",
    "length:short", "length:medium", "length:long",
    "stars:4*", "stars:5*", "stars:6*", "stars:7*", "stars:8*", "stars:9*",
}

_last_request = 0.0


def fetch(url: str) -> bytes:
    """GET with an on-disk cache and at most one osu.ppy.sh request per second."""
    global _last_request
    CACHE.mkdir(parents=True, exist_ok=True)
    path = CACHE / hashlib.sha1(url.encode()).hexdigest()
    if path.exists():
        return path.read_bytes()
    wait = _last_request + 1.05 - time.monotonic()
    if wait > 0:
        time.sleep(wait)
    _last_request = time.monotonic()
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=60) as resp:
        body = resp.read()
    path.write_bytes(body)
    return body


def fetch_json(url: str):
    return json.loads(fetch(url))


def score_page(score_id: int) -> dict:
    html = fetch(f"https://osu.ppy.sh/scores/{score_id}").decode()
    m = re.search(r'<script id="json-show" type="application/json">\s*(.*?)\s*</script>', html, re.S)
    if not m:
        raise RuntimeError(f"no json-show in score page {score_id}")
    return json.loads(m.group(1))


def ranking_players(page: int) -> list[int]:
    html = fetch(f"https://osu.ppy.sh/rankings/osu/global/performance?page={page}").decode()
    ids = []
    for uid in re.findall(r"osu\.ppy\.sh/users/(\d+)/osu", html):
        if int(uid) not in ids:
            ids.append(int(uid))
    return ids


def is_lazer(s: dict) -> bool:
    return s.get("legacy_score_id") is None


def acronyms(s: dict) -> list[str]:
    return [m["acronym"] for m in s["mods"]]


def mods_key(s: dict) -> str:
    acr = sorted(a for a in acronyms(s) if a != "CL")
    return "".join(acr) or "NM"


def client(s: dict) -> str:
    if not is_lazer(s):
        return "stable"
    return "lazer-CL" if "CL" in acronyms(s) else "lazer"


def result(s: dict) -> str:
    if s["statistics"].get("miss", 0) > 0:
        return "miss"
    map_combo = s["beatmap"].get("max_combo")
    full = s["max_combo"] >= map_combo if map_combo is not None else s["is_perfect_combo"]
    return "fc" if full else "sliderbreak"


def length_bucket(s: dict) -> str:
    length = s["beatmap"]["total_length"]
    return "short" if length < 120 else "long" if length > 300 else "medium"


def stars_bucket(s: dict) -> str:
    sr = s["beatmap"]["difficulty_rating"]
    return f"{min(max(int(sr), 4), 9)}*"


def categories(s: dict) -> set[str]:
    mods = mods_key(s)
    cats = {
        "client:" + client(s),
        "mods:" + mods,
        "result:" + result(s),
        "length:" + length_bucket(s),
        "stars:" + stars_bucket(s),
    }
    # Single mods also count on their own, so combinations cover them too.
    for acr in ("HD", "HR", "DT", "NC", "HT", "EZ", "FL"):
        if acr in mods:
            cats.add("mod:" + acr)
    if mods == "NM":
        cats.add("mod:NM")
    return cats


def usable(s: dict) -> bool:
    b = s.get("beatmap") or {}
    return (
        s.get("ruleset_id") == 0
        and s.get("ranked")
        and s.get("pp") is not None
        and b.get("status") in ("ranked", "approved")
        and not b.get("convert")
        # Mod settings this harness does not map (custom rates are fine).
        and all(m["acronym"] in {"HD", "HR", "DT", "NC", "HT", "DC", "EZ", "FL", "NF", "SD", "PF", "SO", "CL", "TD"} for m in s["mods"])
    )


STATISTICS = ("great", "ok", "meh", "miss", "large_tick_hit", "large_tick_miss", "small_tick_hit", "small_tick_miss", "slider_tail_hit")


def compact(s: dict) -> dict:
    """The fields the comparison needs, from a score page."""
    b = s["beatmap"]
    bs = s.get("beatmapset") or {}
    return {
        "id": s["id"],
        "map": f'{bs.get("artist", "?")} - {bs.get("title", "?")} [{b["version"]}]',
        "beatmap_id": b["id"],
        "checksum": b["checksum"],
        "length": b["total_length"],
        "lazer": is_lazer(s),
        "mods": s["mods"],
        "statistics": {k: v for k, v in s["statistics"].items() if k in STATISTICS and v},
        "slider_tails": s["maximum_statistics"].get("slider_tail_hit", 0),
        "max_combo": s["max_combo"],
        "legacy_total_score": s.get("legacy_total_score") or None,
        "pp": s["pp"],
        "stars": b["difficulty_rating"],
    }


HEADER = (
    "Real osu!standard ranked scores with osu!'s own pp and nomod star rating (`stars`, the "
    "beatmap's difficulty_rating), from public score pages; `csharp` is what osu-tools' "
    "PerformanceCalculator gives for the same inputs (committed values: built against "
    "ppy.osu.Game 2026.1204.0). Read by crates/sim/tests/pp_scores.rs, "
    "written by testdata/pp/collect.py."
)


def write_scores(scores: list[dict]) -> None:
    # One score per line: small and diff-friendly.
    lines = ",\n".join("  " + json.dumps(s, ensure_ascii=False, separators=(",", ":")) for s in scores)
    text = "{\n" + f' "about": {json.dumps(HEADER)},\n "scores": [\n{lines}\n ]\n' + "}\n"
    (HERE / "scores.json").write_text(text)


def load_scores() -> list[dict]:
    path = HERE / "scores.json"
    return json.loads(path.read_text())["scores"] if path.exists() else []


def csharp_values(cmd: str, score: dict, stars_cache: dict) -> dict:
    """pp and nomod stars from osu-tools' PerformanceCalculator (`cmd` runs it)."""
    osu = ROOT / "testdata" / "cache" / "pp" / "osu" / f"{score['beatmap_id']}.osu"
    if hashlib.md5(osu.read_bytes()).hexdigest() != score["checksum"]:
        raise RuntimeError(f"{osu} is not the score's beatmap: run scripts/fetch-testdata.sh")

    def run(*args: str) -> dict:
        out = subprocess.run([cmd, *args, "-j"], capture_output=True, text=True, check=True).stdout
        return json.loads(out[out.index("{"):])

    if osu not in stars_cache:
        stars_cache[osu] = run("difficulty", str(osu))["results"][0]["attributes"]["star_rating"]

    st = score["statistics"]
    args = ["simulate", "osu", str(osu)]
    for mod in score["mods"]:
        args += ["-m", mod["acronym"].lower()]
        for key, value in (mod.get("settings") or {}).items():
            args += ["-o", f'{mod["acronym"]}_{key}={str(value).lower() if isinstance(value, bool) else value}']
    args += ["--goods", str(st.get("ok", 0)), "--mehs", str(st.get("meh", 0)), "-X", str(st.get("miss", 0))]
    args += ["--combo", str(score["max_combo"])]
    if score["lazer"]:
        args += ["--large-tick-misses", str(st.get("large_tick_miss", 0))]
        args += ["--slider-tail-misses", str(score["slider_tails"] - st.get("slider_tail_hit", 0))]
    if score["legacy_total_score"]:
        args += ["-l", str(score["legacy_total_score"])]
    sim = run(*args)
    stats = sim["score"]["statistics"]
    assert (stats.get("great", 0), stats.get("ok", 0), stats.get("meh", 0), stats.get("miss", 0)) == (
        st.get("great", 0), st.get("ok", 0), st.get("meh", 0), st.get("miss", 0)), (score["id"], stats)
    return {"pp": sim["performance_attributes"]["pp"], "stars": stars_cache[osu]}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--count", type=int, default=50)
    ap.add_argument(
        "--csharp",
        metavar="CMD",
        help="only add the `csharp` values to scores.json; CMD runs osu-tools' PerformanceCalculator "
        "(e.g. a script doing `dotnet PerformanceCalculator.dll \"$@\"`); needs scripts/fetch-testdata.sh first",
    )
    args = ap.parse_args()

    if args.csharp:
        scores = load_scores()
        stars_cache: dict = {}
        for score in scores:
            score["csharp"] = csharp_values(args.csharp, score, stars_cache)
            print(f'{score["id"]}: osu! {score["pp"]} / C# {score["csharp"]["pp"]:.3f}', file=sys.stderr)
        write_scores(scores)
        return

    previous = load_scores()
    pool: dict[int, dict] = {}

    def add(s: dict) -> None:
        if usable(s):
            pool.setdefault(s["id"], s)

    def pool_categories() -> set[str]:
        return set().union(set(), *(categories(s) for s in pool.values()))

    for i, page in enumerate(RANKING_PAGES):
        if i >= 6 and WANTED <= pool_categories():
            break
        for uid in ranking_players(page)[:PLAYERS_PER_PAGE]:
            for offset in (0, 100):
                for s in fetch_json(f"https://osu.ppy.sh/users/{uid}/scores/best?mode=osu&limit=100&offset={offset}"):
                    add(s)
    missing = WANTED - pool_categories()
    print(f"{len(pool)} candidate scores; not found: {sorted(missing) or 'none'}", file=sys.stderr)

    chosen: list[dict] = []
    for sid in REQUIRED_SCORES:
        chosen.append(score_page(sid))

    covered: set[str] = set()
    per_map: dict[int, int] = {}
    for s in chosen:
        covered |= categories(s)
        per_map[s["beatmap_id"]] = per_map.get(s["beatmap_id"], 0) + 1

    # Greedy cover: take the candidate adding the most uncovered categories,
    # at most one score per map; then fill up to `count` by rarest categories.
    candidates = sorted(pool.values(), key=lambda s: s["id"])
    while len(chosen) < args.count:
        best, gain = None, -1
        counts: dict[str, int] = {}
        for s in chosen:
            for c in categories(s):
                counts[c] = counts.get(c, 0) + 1
        for s in candidates:
            if any(s["id"] == c["id"] for c in chosen) or per_map.get(s["beatmap_id"], 0) >= 1:
                continue
            cats = categories(s)
            g = 100 * len(cats - covered) + sum(1.0 / (1 + counts.get(c, 0)) for c in cats)
            if g > gain:
                best, gain = s, g
        if best is None:
            break
        page = score_page(best["id"])
        if not usable(page):
            candidates.remove(best)
            continue
        chosen.append(page)
        covered |= categories(page)
        per_map[page["beatmap_id"]] = per_map.get(page["beatmap_id"], 0) + 1

    scores = [compact(s) for s in chosen]
    for old in previous:
        # keep fields added afterwards (`csharp`) when the score did not change
        new = next((s for s in scores if s["id"] == old["id"]), None)
        if new is not None and "csharp" in old and all(new[k] == old[k] for k in new):
            new["csharp"] = old["csharp"]
    write_scores(scores)
    maps = sorted({(s["beatmap_id"], s["checksum"]) for s in scores})
    (HERE / "beatmaps.txt").write_text(
        "# <beatmap id> <md5> of the scores in scores.json, fetched by scripts/fetch-testdata.sh\n"
        + "".join(f"{bid} {md5}\n" for bid, md5 in maps)
    )

    all_cats = sorted(set().union(*(categories(s) for s in chosen)))
    print(f"{len(chosen)} scores on {len(maps)} maps; categories: {' '.join(all_cats)}", file=sys.stderr)


if __name__ == "__main__":
    main()
