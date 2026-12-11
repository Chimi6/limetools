#!/usr/bin/env bash
# The pdf module's build (scripts/check-wasm.sh runs this in place of its
# default when a module has one). Two builds of one crate, in target/pdf/:
#   pdf.wasm        the full module (feature `full`, the default): the
#                   core plus page text, redaction, scrubbing, compression
#   pdf-core.wasm   the core alone: load, save and repair, page
#                   operations, drawing, metadata, encryption; no content
#                   interpreter and no JPEG codec
# One pdf.js loads either (`loadPdf()` the core, `loadPdf({ full: true })`
# the full build). Then the smoke test of both under node, each build's
# size budget, and the list of release files in target/pdf/artifacts.txt
# ("source-path name" lines) for package.sh.
# Usage: wasm/pdf/build.sh   (from anywhere; CARGO_ENCODED_RUSTFLAGS as
# check-wasm.sh sets it is honoured)
set -euo pipefail
cd "$(dirname "$0")/../.."
here="wasm/pdf"
out="target/pdf"
mkdir -p "$out"
built="target/wasm32-unknown-unknown/release/limetools_pdf_wasm.wasm"
build() {
  cargo build --release --quiet --target wasm32-unknown-unknown -p limetools-pdf-wasm "$@"
}
build
cp "$built" "$out/pdf.wasm"
build --no-default-features
cp "$built" "$out/pdf-core.wasm"
node "$here/smoke.mjs" "$out/pdf.wasm" "$out/pdf-core.wasm"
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
check "$out/pdf.wasm" "$here/size-budget"
check "$out/pdf-core.wasm" "$here/size-budget-core"
cat > "$out/artifacts.txt" <<EOF
$out/pdf.wasm pdf.wasm
$out/pdf-core.wasm pdf-core.wasm
$here/pdf.js pdf.js
EOF
exit "$failed"
