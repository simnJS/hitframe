#!/usr/bin/env python3
"""Refresh the curated catalog against o!rdr and validate each downloaded .osk."""

import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import urlparse
from urllib.request import Request, urlopen

HERE = Path(__file__).resolve().parent
API = "https://apis.issou.best/ordr/skins?page=1&pageSize=500"
USER_AGENT = "osu-replay-renderer/0.1"
LIMIT = 100 * 1024 * 1024

# o!rdr key | stable ID | display name override | style tags
# Mode and display names cross-checked against osuskins.org/best/ and its skin index.
# The list includes multi-mode skins with standard assets.
SELECTION = """
default|danser-default|Danser Default (Redd Glass)|colourful
aristia_edit_trail|aristia||clean
RafisHDDT2018-03-26|rafis-hddt-2018||minimal
baconBoiCK1.0_blue|vaxei-bacon-blue||clean
whitecatCK1.0|whitecat-1-0||dark,clean
FreedomDiveBTMC|freedom-dive||colourful
-atmosphere-|atmosphere|a t m o s p h e r e|minimal
whitecat_2_1_old_ck|whitecat-2-1|WhiteCat 2.1 Old (CK)|clean
MonkoEdit|monko-edit||clean
whitecatCK2.0|whitecat-2-0||clean
baconBoiCK1.0|vaxei-bacon||clean
aetrna_aug_2020_fir3ba7|aetrna-2020||clean
boop|boop||minimal
re_owotuna_v1_1_selyu|re-owotuna-selyu||colourful
YUGEN|yugen||clean
seoul_v10|seoul-v10||minimal
aetrnaaberratefujiwara_v3|aetrna-fujiwara-v3|aetrnaaberrateFujiwara v3|clean
azerite_1_2|azerite-1-2||clean
FlyingTunaSelyu2.2|flyingtuna-selyu||anime
boop_2_0_paraqeet|boop-2-0||clean
tekkito|tekkito||minimal
whitecat_2_1_dt_ck_rk|whitecat-2-1-dt||clean
varvalian_delis|varvalian||minimal
rafisHDDT2021rk|rafis-hddt-2020||clean
black_and_white_white_cursor|black-and-white||minimal
blooxoo|blooxoo||clean
shige33|shigetora-33||minimal
xoomoon_frankie_edit|xoomoon-frankie||colourful
bloo_v1_1|bloo-1-1||clean
planetsJesusOmega|planets-jesusomega||colourful
seoul_v9_pineapple_color|seoul-v9-pineapple||colourful
mathi_ensalada_v1_5_blue_cursor|mathi-ensalada-blue||clean
bubbleskin20_10_09|bubbleskin-2020||colourful
bloomoon|bloomoon-original||clean
mrekk_3_0_abyssal|mrekk-3-0-abyssal||dark
ryanstolefromkevin|ryanstolefromkevin||clean
azer8dusk|azer-8-dusk||dark
azer-ite|azer-ite|Azer -ite|clean
chocomint1_skin_blend_2_2|chocomint-skin-blend||clean
choco_boi_blue|choco-boi-blue||clean
andromeda_v2_0|andromeda-v2||dark
mrekk_2_0_nm|mrekk-2-0-nm||clean
zylice_oka|zylice||clean
lifeline_v3_dt|lifeline-v3-dt||clean
tunayugen_oka|tunayugen||clean
minimalist_2_0|minimalist-2-0||minimal
rafisNecrofantasia2.0rk|rafis-necrofantasia||clean
shige18|shigetora-18||clean
Azer2018|azer-2018||clean
"""

# Credits supplied by the osuskins.org index where o!rdr lists "Unknown".
CREATOR_CREDITS = {
    "aristia_edit_trail": "[Garin] + Aristia + Various",
    "RafisHDDT2018-03-26": "DDK RPK",
    "baconBoiCK1.0_blue": "cyperdark",
    "FreedomDiveBTMC": "BTMC / JesusOmega / MyniMyxii / Tofumang / Kazu",
    "whitecat_2_1_old_ck": "cyperdark",
    "MonkoEdit": "Monko2k/Rektygon",
    "aetrna_aug_2020_fir3ba7": "Coralruler",
    "boop": "ryuk",
    "re_owotuna_v1_1_selyu": "Mekami & cyperdark",
    "aetrnaaberratefujiwara_v3": "Various Artists",
    "FlyingTunaSelyu2.2": "Selyu",
    "whitecat_2_1_dt_ck_rk": "cyperdark",
    "varvalian_delis": "delisha",
    "blooxoo": "Sc4rYSaiyajin",
    "shige33": "Seouless",
    "rafisNecrofantasia2.0rk": "R/K",
}


def request(url):
    return urlopen(Request(url, headers={"User-Agent": USER_AGENT}), timeout=45)


def download(entry, directory):
    key, slug, display_name, tags, row = entry
    url = row["url"]
    parsed = urlparse(url)
    if parsed.scheme != "https" or parsed.netloc != "dl.issou.best" or not parsed.path.endswith(".osk"):
        raise ValueError(f"{key}: unexpected download URL {url}")
    archive = directory / f"{slug}.osk"
    digest, size = hashlib.sha256(), 0
    with request(url) as response, archive.open("wb") as file:
        while chunk := response.read(256 * 1024):
            size += len(chunk)
            if size > LIMIT:
                raise ValueError(f"{key}: download exceeds the server's skin limit")
            file.write(chunk)
            digest.update(chunk)
    name = display_name or re.sub(r"^(?:[-#]\s*|《[^》]+》\s*)+", "", row["presentationName"]).strip(" -#")
    author = row["author"].strip()
    if not author or author.lower() == "unknown":
        author = CREATOR_CREDITS.get(key, "Unknown")
    return dict(id=slug, name=name, author=author or "Unknown", source_url=url,
                sha256=digest.hexdigest(), size=size, popularity=row["timesUsed"],
                tags=(["popular"] if row["timesUsed"] >= 10000 else []) + tags.split(","))


def main():
    with request(API) as response:
        rows = {row["skin"]: row for row in json.load(response)["skins"]}
    selection = []
    for line in SELECTION.strip().splitlines():
        key, slug, name, tags = line.split("|")
        selection.append((key, slug, name, tags, rows[key]))

    with tempfile.TemporaryDirectory(prefix=".catalog-", dir=HERE) as temporary:
        directory = Path(temporary)
        with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
            skins = list(pool.map(lambda entry: download(entry, directory), selection))
        skins.sort(key=lambda skin: (-skin["popularity"], skin["id"]))
        subprocess.run(
            ["cargo", "run", "--quiet", "-p", "osu-replay-server",
             "--example", "validate_catalog_skin", "--",
             *(str(directory / f'{skin["id"]}.osk') for skin in skins)],
            cwd=HERE.parent, check=True,
        )
        output = directory / "catalog.json"
        output.write_text(json.dumps(skins, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        os.replace(output, HERE / "catalog.json")
    print(f"Verified and wrote {len(skins)} skins")


if __name__ == "__main__":
    main()
