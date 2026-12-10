#!/usr/bin/env bash
# Fails when a module's WebAssembly crate (wasm/<m>) and its core crate
# (crates/<m>) carry different versions: both ship from one tag,
# <m>-v<version>. With a module and version, also checks they are that one.
# Usage: scripts/check-versions.sh [module version]
set -euo pipefail
cd "$(dirname "$0")/.."
version_of() { grep -m1 '^version = ' "$1" | sed -E 's/version = "(.*)"/\1/'; }
failed=0
for d in wasm/*/; do
  m="$(basename "$d")"
  core="$(version_of "crates/${m}/Cargo.toml")"
  wasm="$(version_of "wasm/${m}/Cargo.toml")"
  echo "${m}: crates ${core}, wasm ${wasm}"
  if [ "$core" != "$wasm" ]; then
    echo "${m}: wasm/${m}/Cargo.toml version does not match crates/${m}/Cargo.toml" >&2
    failed=1
  fi
done
if [ $# -eq 2 ]; then
  if [ ! -f "wasm/$1/Cargo.toml" ]; then
    echo "no module named $1" >&2
    exit 1
  fi
  actual="$(version_of "wasm/$1/Cargo.toml")"
  if [ "$actual" != "$2" ]; then
    echo "tag says $1 $2, wasm/$1/Cargo.toml says ${actual}" >&2
    failed=1
  fi
fi
exit "$failed"
