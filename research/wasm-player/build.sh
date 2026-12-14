#!/usr/bin/env bash
# Build the WASM player bundle into research/wasm-player/pkg/
# Usage:
#   ./build.sh                 # default: WebGPU + WebGL2 fallback
#   ./build.sh --webgpu-only   # smaller .wasm (WebGPU only, drops wgpu-core/naga-glsl)
#   ./build.sh --sim-only      # sim + skin + zip only (no wgpu), for size measurement
set -euo pipefail
cd "$(dirname "$0")"

CARGO_FLAGS=(--release --target wasm32-unknown-unknown)
case "${1:-}" in
  --webgpu-only)
    CARGO_FLAGS+=(--no-default-features --features webgpu)
    ;;
  --sim-only)
    CARGO_FLAGS+=(--no-default-features)
    ;;
  "")
    ;;
  *)
    echo "Unknown option: $1" >&2
    exit 1
    ;;
esac

WASM_BINDGEN="${WASM_BINDGEN:-wasm-bindgen}"
WASM_OPT="${WASM_OPT:-wasm-opt}"

echo "==> cargo build ${CARGO_FLAGS[*]}"
cargo build "${CARGO_FLAGS[@]}"

TARGET_DIR="${CARGO_TARGET_DIR:-target}"
WASM_PATH="$TARGET_DIR/wasm32-unknown-unknown/release/osu_wasm_player.wasm"

echo "==> wasm-bindgen -> pkg/"
mkdir -p pkg
"$WASM_BINDGEN" --target web --out-dir pkg "$WASM_PATH"

RAW_BYTES=$(stat -c%s pkg/osu_wasm_player_bg.wasm)
echo "Raw .wasm after wasm-bindgen: $RAW_BYTES bytes ($(numfmt --to=iec-i --suffix=B "$RAW_BYTES"))"

if command -v "$WASM_OPT" >/dev/null 2>&1 || [ -x "$WASM_OPT" ]; then
  echo "==> wasm-opt -Oz"
  "$WASM_OPT" -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals \
    -o pkg/osu_wasm_player_bg.opt.wasm pkg/osu_wasm_player_bg.wasm
  mv pkg/osu_wasm_player_bg.opt.wasm pkg/osu_wasm_player_bg.wasm
  OPT_BYTES=$(stat -c%s pkg/osu_wasm_player_bg.wasm)
  echo "After wasm-opt -Oz:          $OPT_BYTES bytes ($(numfmt --to=iec-i --suffix=B "$OPT_BYTES"))"
else
  echo "Note: wasm-opt not found in PATH; skipping binaryen optimization."
fi

if command -v gzip >/dev/null 2>&1; then
  GZ_BYTES=$(gzip -9 -c pkg/osu_wasm_player_bg.wasm | wc -c)
  echo "gzip -9:                     $GZ_BYTES bytes ($(numfmt --to=iec-i --suffix=B "$GZ_BYTES"))"
fi
if command -v brotli >/dev/null 2>&1; then
  BR_BYTES=$(brotli -q 11 -c pkg/osu_wasm_player_bg.wasm | wc -c)
  echo "brotli -q 11:                $BR_BYTES bytes ($(numfmt --to=iec-i --suffix=B "$BR_BYTES"))"
fi
