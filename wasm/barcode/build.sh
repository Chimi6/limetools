#!/usr/bin/env bash
# The barcode module's build (scripts/check-wasm.sh runs this in place of
# its default when a module has one). Three builds of one crate, in
# target/barcode/:
#   barcode.wasm             the decoder (feature `decode`, the default)
#   barcode-encode-qr.wasm   the QR encoder alone (`encode-qr`)
#   barcode-encode-1d.wasm   the 1D encoder alone (`encode-linear`)
# A page that only writes codes loads an encoder build and never the
# decoder (and the other way round). Then the smoke test of all three under
# node, each build's size budget, and the list of release files in
# target/barcode/artifacts.txt ("source-path name" lines) for package.sh.
# Usage: wasm/barcode/build.sh   (from anywhere; CARGO_ENCODED_RUSTFLAGS as
# check-wasm.sh sets it is honoured)
set -euo pipefail
cd "$(dirname "$0")/../.."
here="wasm/barcode"
out="target/barcode"
mkdir -p "$out"
built="target/wasm32-unknown-unknown/release/limetools_barcode_wasm.wasm"
build() {
  cargo build --release --quiet --target wasm32-unknown-unknown -p limetools-barcode-wasm "$@"
}
build
cp "$built" "$out/barcode.wasm"
build --no-default-features --features encode-qr
cp "$built" "$out/barcode-encode-qr.wasm"
build --no-default-features --features encode-linear
cp "$built" "$out/barcode-encode-1d.wasm"
node "$here/smoke.mjs" "$out/barcode.wasm" "$out/barcode-encode-qr.wasm" "$out/barcode-encode-1d.wasm"
failed=0
check() {
  local wasm="$1" budget_file="$2"
  local actual gzipped budget
  actual="$(wc -c < "$wasm" | tr -d ' ')"
  gzipped="$(gzip -9c "$wasm" | wc -c | tr -d ' ')"
  budget="$(tr -d '[:space:]' < "$budget_file")"
  echo "$(basename "$wasm"): ${actual} bytes, ${gzipped} gzipped (budget ${budget}, ${budget_file})"
  if [ "$actual" -gt "$budget" ]; then
    echo "$(basename "$wasm") exceeds its size budget" >&2
    failed=1
  fi
}
check "$out/barcode.wasm" "$here/size-budget"
check "$out/barcode-encode-qr.wasm" "$here/size-budget-encode-qr"
check "$out/barcode-encode-1d.wasm" "$here/size-budget-encode-1d"
cat > "$out/artifacts.txt" <<EOF
$out/barcode.wasm barcode.wasm
$out/barcode-encode-qr.wasm barcode-encode-qr.wasm
$out/barcode-encode-1d.wasm barcode-encode-1d.wasm
$here/barcode.js barcode.js
$here/barcode-encode.js barcode-encode.js
EOF
exit "$failed"
