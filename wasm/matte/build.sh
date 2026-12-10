#!/usr/bin/env bash
# The matte module's build (scripts/check-wasm.sh runs this in place of its
# default when a module has one). Two builds of one crate, both with 128-bit
# SIMD, in target/matte/:
#   matte-threads.wasm  wasm32-wasip1-threads: shared memory, a thread pool
#   matte.wasm          wasm32-unknown-unknown: one thread, the fallback
# Then the smoke test of both under node, each module's size budget
# (size-budget, size-budget-threads), and the list of release files in
# target/matte/artifacts.txt ("source-path name" lines) for package.sh.
# Usage: wasm/matte/build.sh   (from anywhere; CARGO_ENCODED_RUSTFLAGS as
# check-wasm.sh sets it is honoured)
set -euo pipefail
cd "$(dirname "$0")/../.."
here="wasm/matte"
out="target/matte"
separator=$'\037'
base="${CARGO_ENCODED_RUSTFLAGS:-}"
add() { if [ -n "$base" ]; then printf '%s%s%s' "$base" "$separator" "$1"; else printf '%s' "$1"; fi; }
simd="-Ctarget-feature=+simd128"
# The shared memory may grow to 4 GiB; the loader asks for less (2 GiB by
# default) and halves that until the engine grants it.
CARGO_ENCODED_RUSTFLAGS="$(add "$simd")${separator}-Clink-arg=--max-memory=4294967296" \
  cargo build --release --quiet --target wasm32-wasip1-threads -p limetools-matte-wasm --target-dir "$out"
CARGO_ENCODED_RUSTFLAGS="$(add "$simd")" \
  cargo build --release --quiet --target wasm32-unknown-unknown -p limetools-matte-wasm --target-dir "$out"
threads="$out/wasm32-wasip1-threads/release/limetools_matte_wasm.wasm"
single="$out/wasm32-unknown-unknown/release/limetools_matte_wasm.wasm"
node "$here/smoke.mjs" "$threads" "$single"
failed=0
check() {
  local wasm="$1" name="$2" budget_file="$3"
  local actual gzipped budget
  actual="$(wc -c < "$wasm" | tr -d ' ')"
  gzipped="$(gzip -9c "$wasm" | wc -c | tr -d ' ')"
  budget="$(tr -d '[:space:]' < "$budget_file")"
  echo "${name}: ${actual} bytes, ${gzipped} gzipped (budget ${budget}, ${budget_file})"
  if [ "$actual" -gt "$budget" ]; then
    echo "${name} exceeds its size budget" >&2
    failed=1
  fi
}
check "$single" matte.wasm "$here/size-budget"
check "$threads" matte-threads.wasm "$here/size-budget-threads"
cat > "$out/artifacts.txt" <<EOF
$single matte.wasm
$threads matte-threads.wasm
$here/matte.js matte.js
$here/matte-worker.js matte-worker.js
$here/convert.mjs convert.mjs
EOF
exit "$failed"
