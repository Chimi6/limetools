#!/usr/bin/env bash
# The vision module's build (scripts/check-wasm.sh runs this in place of its
# default): one module, one thread, 128-bit SIMD; the smoke test; the size
# budget; and the list of release files, which has the converter too.
# Usage: wasm/vision/build.sh   (CARGO_ENCODED_RUSTFLAGS as check-wasm.sh
# sets it is honoured)
set -euo pipefail
cd "$(dirname "$0")/../.."
separator=$'\037'
base="${CARGO_ENCODED_RUSTFLAGS:-}"
export CARGO_ENCODED_RUSTFLAGS="${base:+${base}${separator}}-Ctarget-feature=+simd128"
cargo build --release --quiet --target wasm32-unknown-unknown -p limetools-vision-wasm
wasm="target/wasm32-unknown-unknown/release/limetools_vision_wasm.wasm"
node wasm/vision/smoke.mjs "$wasm"
actual="$(wc -c < "$wasm" | tr -d ' ')"
gzipped="$(gzip -9c "$wasm" | wc -c | tr -d ' ')"
budget="$(tr -d '[:space:]' < wasm/vision/size-budget)"
echo "vision.wasm: ${actual} bytes, ${gzipped} gzipped (budget ${budget}, wasm/vision/size-budget)"
mkdir -p target/vision
{
  echo "$wasm vision.wasm"
  echo "wasm/vision/vision.js vision.js"
  echo "wasm/vision/convert.mjs convert.mjs"
  echo "wasm/vision/convert-text.mjs convert-text.mjs"
} > target/vision/artifacts.txt
if [ "$actual" -gt "$budget" ]; then
  echo "vision.wasm exceeds its size budget" >&2
  exit 1
fi
