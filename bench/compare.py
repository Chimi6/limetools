#!/usr/bin/env python3
"""Test-time comparison of limetools' barcode decoder with zxing-cpp.

Never shipped and never a dependency of the module: zxing-cpp is used here
only as a reference, through its Python package, on the same images.

  python3 -m venv .venv && .venv/bin/pip install zxing-cpp pillow
  cargo build --release -p limetools-barcode --features testkit --example rates --example decode_pgm

  # 1. The synthetic set (bench/out/synthetic), same seeds as the rates table:
  .venv/bin/python bench/compare.py synthetic [--n 40]
  # 2. zxing-cpp's own sample photos (Apache-2.0), fetched into bench/samples:
  .venv/bin/python bench/compare.py samples

Prints Markdown tables of decode rates for both decoders, in their
still-image modes (ours with try_harder, zxing-cpp's defaults: try harder,
rotate, downscale, invert) and their fast modes (ours by default, zxing-cpp
with try_rotate, try_downscale and try_invert off), and the time per image.
"""

import os
import subprocess
import sys
import time
from collections import defaultdict
from pathlib import Path

import zxingcpp
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "bench" / "out"
SAMPLES = ROOT / "bench" / "samples"
EXAMPLES = ROOT / "target" / "release" / "examples"

ZX_NAMES = {
    "EAN13": "ean_13", "EAN8": "ean_8", "UPCA": "upc_a", "UPCE": "upc_e",
    "Code128": "code_128", "Code39": "code_39", "ITF": "itf", "Codabar": "codabar",
}
FORMATS = ["ean_13", "ean_8", "upc_a", "upc_e", "code_128", "code_39", "itf", "codabar"]
ZX_FORMATS = [getattr(zxingcpp.BarcodeFormat, n) for n in ZX_NAMES]


def normalise(fmt, text):
    """A result in limetools' terms: Codabar without its start and stop
    letters; a 13-digit EAN beginning with 0 as UPC-A; UPC-E as its 8
    digits (zxing-cpp gives the expanded 13 in some modes)."""
    if fmt == "codabar" and len(text) >= 2 and text[0] in "ABCD" and text[-1] in "ABCD":
        return fmt, text[1:-1]
    if fmt in ("ean_13", "upc_a") and len(text) == 13 and text[0] == "0":
        return "upc_a", text[1:]
    return fmt, text


def same(want_fmt, want, found):
    """Whether `found` (format, text) pairs hold the expected code; UPC-E
    also matches its expansion to UPC-A."""
    if (want_fmt, want) in found:
        return True
    if want_fmt == "ean_13" and want[0] == "0" and ("upc_a", want[1:]) in found:
        return True
    if want_fmt == "upc_e":
        canon = lambda t: (upce_expand(t) if len(t) == 8 else t[-12:]).lstrip("0")
        return any(f == "upc_e" and canon(t) == canon(want) for f, t in found)
    return False


def upce_expand(t):
    s, d, c = t[0], t[1:7], t[7]
    a, b, x, y, z, last = d
    if last in "012":
        body = a + b + last + "0000" + x + y + z
    elif last == "3":
        body = a + b + x + "00000" + y + z
    elif last == "4":
        body = a + b + x + y + "00000" + z
    else:
        body = a + b + x + y + z + "0000" + last
    return s + body + c


def zxing(path, fast):
    img = Image.open(path).convert("L")
    t = time.perf_counter()
    if fast:
        found = zxingcpp.read_barcodes(img, formats=ZX_FORMATS, try_rotate=False, try_downscale=False,
                                       try_invert=False, text_mode=zxingcpp.TextMode.Plain)
    else:
        found = zxingcpp.read_barcodes(img, formats=ZX_FORMATS, text_mode=zxingcpp.TextMode.Plain)
    ms = (time.perf_counter() - t) * 1000
    out = []
    for b in found:
        name = ZX_NAMES.get(b.format.name)
        if name:
            out.append(normalise(name, b.text))
    return out, ms


def ours(paths, harder):
    exe = EXAMPLES / "decode_pgm"
    results = defaultdict(list)
    times = {}
    for i in range(0, len(paths), 200):
        chunk = [str(p) for p in paths[i:i + 200]]
        args = [str(exe)] + (["--harder"] if harder else []) + chunk
        out = subprocess.run(args, check=True, capture_output=True, text=True).stdout
        for line in out.splitlines():
            file, fmt, text, ms = line.split("\t")
            times[file] = float(ms)
            if fmt != "-":
                results[file].append((fmt, text))
    return results, times


def table(rows, columns, title):
    print(f"\n{title}\n")
    print("| set | " + " | ".join(columns) + " |")
    print("|---|" + "--:|" * len(columns))
    for name, cells in rows:
        print(f"| {name} | " + " | ".join(cells) + " |")


def synthetic(n):
    d = OUT / "synthetic"
    d.mkdir(parents=True, exist_ok=True)
    subprocess.run([str(EXAMPLES / "rates"), "--n", str(n), "--write", str(d)], check=True, stdout=subprocess.DEVNULL)
    items = [line.split("\t") for line in (d / "manifest.tsv").read_text().splitlines()]
    run_all([(d / f, fmt, text, cond) for f, fmt, text, cond in items], "condition")


def run_all(items, group_name):
    paths = [p for p, *_ in items]
    modes = []
    for harder in (False, True):
        res, times = ours(paths, harder)
        modes.append((f"limetools{' try_harder' if harder else ''}", lambda p, r=res: r.get(str(p), []), times))
    for fast in (True, False):
        res, times = {}, {}
        for p in paths:
            res[str(p)], times[str(p)] = zxing(p, fast)
        modes.append((f"zxing-cpp{' fast' if fast else ' default'}", lambda p, r=res: r[str(p)], times))
    groups = []
    for _, _, _, g in items:
        if g not in groups:
            groups.append(g)
    rows = []
    totals = []
    for g in groups:
        sel = [it for it in items if it[3] == g]
        cells = []
        for name, get, _ in modes:
            ok = sum(1 for p, fmt, text, _ in sel if same(fmt, text, get(p)))
            cells.append(f"{100 * ok / len(sel):.0f}%")
        rows.append((g, cells))
    for name, get, times in modes:
        ok = sum(1 for p, fmt, text, _ in items if same(fmt, text, get(p)))
        wrong = sum(1 for p, fmt, text, _ in items for r in get(p) if not same(fmt, text, [r]))
        ms = sorted(times.values())
        totals.append(f"{name}: {ok}/{len(items)} ({100 * ok / len(items):.1f}%), {wrong} wrong, median {ms[len(ms) // 2]:.2f} ms, mean {sum(ms) / len(ms):.2f} ms")
    table(rows, [m[0] for m in modes], f"Decode rate by {group_name} ({len(items)} images)")
    print()
    for t in totals:
        print("- " + t)


def samples():
    """zxing-cpp's test photographs of the 1D formats (Apache-2.0), fetched
    into bench/samples, never committed."""
    repo = SAMPLES / "zxing-cpp"
    if not repo.exists():
        SAMPLES.mkdir(parents=True, exist_ok=True)
        subprocess.run(["git", "clone", "--depth", "1", "--filter=blob:none", "--sparse",
                        "https://github.com/zxing-cpp/zxing-cpp.git", str(repo)], check=True)
        subprocess.run(["git", "-C", str(repo), "sparse-checkout", "set", "test/samples"], check=True)
    base = repo / "test" / "samples"
    pgm = OUT / "samples"
    pgm.mkdir(parents=True, exist_ok=True)
    items = []
    folder_format = [("ean13-", "ean_13"), ("ean8-", "ean_8"), ("upca-", "upc_a"), ("upce-", "upc_e"),
                     ("code128-", "code_128"), ("code39-", "code_39"), ("itf-", "itf"), ("codabar-", "codabar")]
    for folder in sorted(base.iterdir()):
        fmt = next((f for prefix, f in folder_format if folder.name.startswith(prefix)), None)
        if fmt is None or "ext" in folder.name:
            continue
        for img in sorted(folder.iterdir()):
            if img.suffix.lower() not in (".png", ".jpg", ".jpeg", ".gif", ".webp"):
                continue
            txt = img.with_suffix(".txt")
            if not txt.exists():
                continue
            fmt, text = normalise(fmt, txt.read_bytes().decode("utf-8", "replace").strip("\r\n"))
            out = pgm / f"{folder.name}-{img.stem}.pgm"
            if not out.exists():
                Image.open(img).convert("L").save(out)
            items.append((out, fmt, text, folder.name))
    run_all(items, "sample folder")


if __name__ == "__main__":
    what = sys.argv[1] if len(sys.argv) > 1 else "synthetic"
    n = int(sys.argv[sys.argv.index("--n") + 1]) if "--n" in sys.argv else 40
    if what == "synthetic":
        synthetic(n)
    else:
        samples()
