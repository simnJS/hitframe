# syntax=docker/dockerfile:1
# osu-replay server image: the Rust server + pipeline, the web UI and the skin
# catalog. Renders on the GPU when one is passed to the container (NVIDIA +
# Vulkan), otherwise on the CPU (Mesa lavapipe for wgpu, libx264 for video).
#
# Build from the workspace root (Cargo.lock is git-ignored but used if present):
#   docker build -f deploy/Dockerfile -t osu-replay:$(git rev-parse --short=12 HEAD) .

FROM rust:1-trixie AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release -p osu-replay-server \
 && cp target/release/osu-replay-server /usr/local/bin/osu-replay-server

# Ubuntu 26.04: ffmpeg 8 (the version the encoder is developed against) and Mesa.
FROM ubuntu:26.04
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      ffmpeg mesa-vulkan-drivers libvulkan1 ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /data osu \
 && mkdir -p /data && chown osu:osu /data
COPY --from=build /usr/local/bin/osu-replay-server /usr/local/bin/osu-replay-server
COPY web /app/web
COPY skins/catalog.json /app/skins/catalog.json
ENV PORT=8080 \
    OSU_REPLAY_DATA=/data \
    OSU_REPLAY_WEB_DIR=/app/web \
    SKIN_CATALOG_PATH=/app/skins/catalog.json \
    RUST_LOG=info
USER osu
WORKDIR /data
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s \
  CMD curl -fsS http://127.0.0.1:8080/api/stats >/dev/null || exit 1
CMD ["osu-replay-server"]
