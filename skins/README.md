# Skin catalog

The server loads `skins/catalog.json` relative to its working directory. Set
`SKIN_CATALOG_PATH` to use another file. `SKIN_PREFETCH` controls how many of
the most-used catalog skins to download on startup and defaults to 10. Set it
to 0 for on-demand downloads. The server verifies each archive's size and
SHA-256 before caching it under `$OSU_REPLAY_DATA/skins/<id>/skin.osk`.
It saves a 640×360 frame from its synthetic demo next to the archive as
`preview.jpg` and uses the same scene for built-in and uploaded skins.

From the repository root, run `python3 skins/build_catalog.py` to regenerate
the JSON. The script reads popularity and direct links from the
[o!rdr skin API](https://apis.issou.best/ordr/skins?page=1&pageSize=500), using
the same User-Agent as the server. Its curated list favors highly used
osu!standard skins and recognizable player and community variants. Display
names, modes and missing author credits were reviewed against
[osuskins.org](https://osuskins.org/best/). Mixed-mode skins can qualify if
the renderer can load their standard sprites.

The generator downloads archives into a temporary directory, records their
sizes and hashes, and uses the server crate's `validate_catalog_skin` example
to load them through `osu_skin::Skin::load` and check for circle sprites. It
updates the JSON only after all selected archives pass and then deletes the
archives. Keep catalog IDs stable when editing display names. IDs consist of
lowercase letters or digits separated by hyphens, with `default` and
eight-character alphanumeric IDs reserved for the built-in skin and uploads.
