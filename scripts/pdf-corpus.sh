#!/usr/bin/env bash
# Fetches the real-world PDFs listed in bench/pdf/corpus.txt (pdf.js and
# qpdf test files, pinned by commit) into target/pdf-corpus/<repo>/, skipping
# files already there. They are test inputs only: never committed, never
# shipped. Usage: scripts/pdf-corpus.sh [max-files]
set -euo pipefail
cd "$(dirname "$0")/.."
max="${1:-100000}"
dest=target/pdf-corpus
mkdir -p "$dest"
grep -v '^#' bench/pdf/corpus.txt | head -n "$max" | while read -r repo commit path; do
  dir="$dest/${repo//\//_}"
  file="$dir/$(basename "$path")"
  [ -s "$file" ] && continue
  mkdir -p "$dir"
  echo "https://raw.githubusercontent.com/${repo}/${commit}/${path} ${file}"
done | xargs -P 16 -n 2 sh -c 'curl -fsSL --retry 3 -o "$1" "$0" || { rm -f "$1"; echo "missing: $0" >&2; }'
find "$dest" -name '*.pdf' | wc -l | xargs echo "PDFs in $dest:"
