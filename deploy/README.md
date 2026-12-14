# Deploying osu-replay

Production runs as the `osu-replay` stack on the VPS (`ssh vps`,
`/srv/infra/stacks/osu-replay`), served at https://osu.simnjs.fr through the
hub's reverse proxy. The VPS has no GPU: wgpu renders on the CPU (Mesa
lavapipe) and video is encoded with libx264. On a machine with an NVIDIA GPU,
pass it to the container (`--gpus all` + the NVIDIA Vulkan ICD) and NVENC is used.

Update (from the workspace root, on the PC):

```sh
B=/tmp/osu-replay-build && rm -rf $B && mkdir -p $B
git archive HEAD | tar -x -C $B && cp Cargo.lock $B/
git rev-parse --short=12 HEAD > $B/.build-rev
rsync -az --delete $B/ vps:builds/osu-replay/
ssh vps 'cd ~/builds/osu-replay && REV=$(cat .build-rev) \
  && docker buildx build --builder lowcpu --load -f deploy/Dockerfile -t osu-replay:$REV . \
  && cd /srv/infra/stacks/osu-replay \
  && sed -i "s|image: osu-replay:.*|image: osu-replay:$REV|" compose.yaml \
  && docker compose up -d && git -C /srv/infra commit -q -m "osu-replay $REV" -- stacks/osu-replay/compose.yaml'
```

Data (renders, beatmap and skin caches, SQLite) lives in the stack's `data/`.
Score links need an osu! OAuth application: `OSU_CLIENT_ID`, `OSU_CLIENT_SECRET`
and `OSU_REPLAY_ADMIN_TOKEN` in the stack's `.env`, then open
`/auth/osu/login?token=…` once to link the operator account.
