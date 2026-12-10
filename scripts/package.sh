#!/usr/bin/env bash
# Builds a module's release zip in dist/: <module>.wasm, <module>.js, the
# module's README and demo page, LICENSE, LICENSING.md, NOTICE and a
# SHA256SUMS of those,
# as dist/<module>-<version>-wasm.zip, plus dist/SHA256SUMS of the zip.
# Runs scripts/check-wasm.sh first (build, smoke test, size budget).
# Usage: scripts/package.sh barcode 0.1.0
set -euo pipefail
cd "$(dirname "$0")/.."
module="$1"
version="$2"
./scripts/check-versions.sh "$module" "$version"
./scripts/check-wasm.sh "$module"
name="${module}-${version}-wasm"
rm -rf "dist/${name}" "dist/${name}.zip"
mkdir -p "dist/${name}"
package="limetools-${module}-wasm"
cp "target/wasm32-unknown-unknown/release/${package//-/_}.wasm" "dist/${name}/${module}.wasm"
cp "wasm/${module}/${module}.js" "wasm/${module}/README.md" "dist/${name}/"
if [ -f "wasm/${module}/index.html" ]; then cp "wasm/${module}/index.html" "dist/${name}/"; fi
cp LICENSE LICENSING.md NOTICE "dist/${name}/"
(cd "dist/${name}" && sha256sum -- * > SHA256SUMS)
(cd dist && zip -qr "${name}.zip" "${name}" && rm -r "${name}" && sha256sum -- "${name}.zip" > SHA256SUMS)
cat dist/SHA256SUMS
