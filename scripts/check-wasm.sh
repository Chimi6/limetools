#!/usr/bin/env bash
# Builds every module in wasm/ for wasm32, runs its smoke test under node,
# and fails when a module is larger than the byte count in its
# `size-budget` file. A module with its own `wasm/<m>/build.sh` (several
# builds, other targets) is built by that script instead, which does the
# same checks and lists its release files in target/<m>/artifacts.txt.
# Usage: scripts/check-wasm.sh [module...]
set -euo pipefail
cd "$(dirname "$0")/.."
modules=("$@")
if [ ${#modules[@]} -eq 0 ]; then
  for d in wasm/*/; do modules+=("$(basename "$d")"); done
fi
# Panic locations name source files by absolute path; mapped away, a module
# is the same size wherever it is built and says nothing of the machine.
# Cargo's encoded form (one flag per unit separator) takes a path with
# spaces; RUSTFLAGS, if set, comes first.
separator=$'\037'
flags="--remap-path-prefix=$(pwd)/="
if [ -n "${RUSTFLAGS:-}" ]; then
  flags="$(printf '%s' "$RUSTFLAGS" | tr -s ' ' "$separator")${separator}${flags}"
fi
failed=0
for m in "${modules[@]}"; do
  if [ -x "wasm/${m}/build.sh" ]; then
    CARGO_ENCODED_RUSTFLAGS="$flags" "wasm/${m}/build.sh" || failed=1
    continue
  fi
  package="limetools-${m}-wasm"
  # A module may add its own codegen flags (wasm/<m>/rustflags, e.g.
  # `-C target-feature=+simd128`), whitespace-separated.
  module_flags="$flags"
  if [ -f "wasm/${m}/rustflags" ]; then
    extra="$(tr -s ' \t\n' "$separator" < "wasm/${m}/rustflags" | sed "s/^${separator}//; s/${separator}\$//")"
    if [ -n "$extra" ]; then module_flags="${flags}${separator}${extra}"; fi
  fi
  CARGO_ENCODED_RUSTFLAGS="$module_flags" \
    cargo build --release --quiet --target wasm32-unknown-unknown -p "$package"
  wasm="target/wasm32-unknown-unknown/release/${package//-/_}.wasm"
  node "wasm/${m}/smoke.mjs" "$wasm"
  actual="$(wc -c < "$wasm" | tr -d ' ')"
  gzipped="$(gzip -9c "$wasm" | wc -c | tr -d ' ')"
  budget="$(tr -d '[:space:]' < "wasm/${m}/size-budget")"
  echo "${m}.wasm: ${actual} bytes, ${gzipped} gzipped (budget ${budget}, wasm/${m}/size-budget)"
  if [ "$actual" -gt "$budget" ]; then
    echo "${m}.wasm exceeds its size budget" >&2
    failed=1
  fi
done
exit "$failed"
