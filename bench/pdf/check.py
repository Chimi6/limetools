#!/usr/bin/env python3
"""Checks what the pdf module writes with outside tools (dev only, never
shipped): every corpus file is opened and saved by the `roundtrip` example,
then each output must pass `qpdf --check`, and `pdftotext` must extract the
same text from it as from the original (and `pdfinfo` the same page count).

    cargo build --release -p limetools-pdf --example roundtrip
    python3 bench/pdf/check.py [--encrypt] [--classic] [--every=N] [FILES or DIRS...]

Defaults to target/pdf-corpus (scripts/pdf-corpus.sh) and Sublime's bench
files when given. Needs qpdf and poppler-utils.
"""

import hashlib
import os
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
ROUNDTRIP = os.path.join(ROOT, "target/release/examples/roundtrip")


def run(args, timeout=60):
    try:
        p = subprocess.run(args, capture_output=True, timeout=timeout)
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return -1, b"", b"timeout"


def text(path, password=""):
    code, out, _ = run(["pdftotext", "-upw", password, "-q", path, "-"])
    return hashlib.md5(out).hexdigest() if code == 0 else None


def pages(path, password=""):
    code, out, _ = run(["pdfinfo", "-upw", password, path])
    for line in out.decode("latin-1").splitlines():
        if line.startswith("Pages:"):
            return int(line.split()[1])
    return None


def main():
    flags = [a for a in sys.argv[1:] if a.startswith("--")]
    paths = [a for a in sys.argv[1:] if not a.startswith("--")] or [os.path.join(ROOT, "target/pdf-corpus")]
    files = []
    for p in paths:
        if os.path.isdir(p):
            for d, _, names in os.walk(p):
                files += [os.path.join(d, n) for n in names if n.endswith(".pdf")]
        else:
            files.append(p)
    files.sort()
    every = next((int(f.split("=")[1]) for f in flags if f.startswith("--every=")), 1)
    files = files[::every]
    out = tempfile.mkdtemp(prefix="pdf-check-")
    extra = []
    password = ""
    if "--encrypt" in flags:
        extra = ["--encrypt", "u"]
        password = "u"
    if "--classic" in flags:
        extra.append("--classic")

    def one(path):
        name = os.path.basename(path)
        target = os.path.join(out, name)
        code, stdout, stderr = run([ROUNDTRIP, out, *extra, path], timeout=120)
        if not os.path.exists(target):
            return ("not-saved", name, (stdout + stderr).decode("latin-1").strip()[-200:])
        code, so, se = run(["qpdf", "--password=" + password, "--check", target])
        # qpdf exits 0 when clean, 3 with warnings, 2 with errors. Errors
        # it also finds in the original (a damaged stream copied as it is)
        # are the input's own.
        original, _, _ = run(["qpdf", "--check", path])
        if code == 2 and original != 2:
            return ("qpdf-error", name, (so + se).decode("latin-1").strip()[-300:])
        warned = code == 3
        before, after = text(path), text(target, password)
        if before is not None and before != after:
            return ("text-differs", name, "")
        if pages(path) is not None and pages(path) != pages(target, password):
            return ("pages-differ", name, "")
        if warned:
            # Warnings qpdf also gives on the original are the input's own.
            if original == 0:
                return ("qpdf-warning", name, (so + se).decode("latin-1").strip()[-300:])
        return ("ok", name, "")

    with ThreadPoolExecutor(max_workers=os.cpu_count()) as pool:
        results = list(pool.map(one, files))
    known_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "known.txt")
    known = {line.split()[0] for line in open(known_path) if line.strip() and not line.startswith("#")}
    results = [("known", n, d) if k not in ("ok", "not-saved") and n in known else (k, n, d) for k, n, d in results]
    counts = {}
    for kind, name, detail in results:
        counts[kind] = counts.get(kind, 0) + 1
        if kind not in ("ok", "not-saved", "known"):
            print(f"{kind:14} {name} {' '.join(detail.split())[-160:]}")
    print(" ".join(f"{k}={v}" for k, v in sorted(counts.items())), f"(of {len(files)})")
    bad = sum(v for k, v in counts.items() if k in ("qpdf-error", "text-differs", "pages-differ"))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
