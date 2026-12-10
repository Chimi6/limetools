#!/usr/bin/env bash
# Prints a module's CHANGELOG section for a version, for release notes.
# Usage: scripts/changelog-section.sh barcode 0.1.0
set -euo pipefail
cd "$(dirname "$0")/.."
heading="## [$1 $2]"
awk -v heading="$heading" '
  index($0, heading) == 1 { printing = 1; next }
  printing && /^## \[/ { exit }
  printing { print }
' CHANGELOG.md
