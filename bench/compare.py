#!/usr/bin/env python3
"""Test-time comparison of limetools' barcode decoder with zxing-cpp (and,
for QR codes, quirc and qr-scanner).

Never shipped and never a dependency of the module: the other decoders are
used here only as references, on the same images.

  python3 -m venv .venv && .venv/bin/pip install zxing-cpp pillow
  cargo build --release -p limetools-barcode --features testkit --example rates --example decode_pgm

  # 1. The synthetic set (bench/out/synthetic), same seeds as the rates table:
  .venv/bin/python bench/compare.py synthetic [--n 40]
  # 2. zxing-cpp's own sample photos (Apache-2.0), fetched into bench/samples:
  .venv/bin/python bench/compare.py samples
  # 3. QR: the synthetic set of the qr_rates example, and zxing-cpp's QR
  #    sample photos; also against quirc (cloned and built with cc) and
  #    qr-scanner (npm pack; run under node), both fetched into bench/samples:
  cargo build --release -p limetools-barcode --features testkit --example qr_rates --example decode_pgm
  .venv/bin/python bench/compare.py qr-synthetic [--n 40]
  .venv/bin/python bench/compare.py qr-samples

Prints Markdown tables of decode rates for both decoders, in their
still-image modes (ours with try_harder, zxing-cpp's defaults: try harder,
rotate, downscale, invert) and their fast modes (ours by default, zxing-cpp
with try_rotate, try_downscale and try_invert off), and the time per image.
"""

import json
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


# ---- QR codes -------------------------------------------------------------

QUIRC = SAMPLES / "quirc"
QR_SCANNER = SAMPLES / "qr-scanner"


def qr_tools():
    """quirc built from a fresh clone, and qr-scanner's worker from npm,
    both into bench/samples (never committed)."""
    SAMPLES.mkdir(parents=True, exist_ok=True)
    if not QUIRC.exists():
        subprocess.run(["git", "clone", "--depth", "1", "https://github.com/dlbeer/quirc.git", str(QUIRC)], check=True)
    exe = SAMPLES / "quirc_pgm"
    if not exe.exists():
        lib = QUIRC / "lib"
        subprocess.run(["cc", "-O2", f"-I{lib}", str(ROOT / "bench" / "quirc_pgm.c"),
                        *[str(c) for c in sorted(lib.glob("*.c"))], "-lm", "-o", str(exe)], check=True)
    worker = QR_SCANNER / "package" / "qr-scanner-worker.min.js"
    if not worker.exists():
        QR_SCANNER.mkdir(parents=True, exist_ok=True)
        subprocess.run(["npm", "pack", "qr-scanner@1.4.2", "--pack-destination", str(QR_SCANNER)], check=True,
                       stdout=subprocess.DEVNULL)
        tgz = next(QR_SCANNER.glob("qr-scanner-*.tgz"))
        subprocess.run(["tar", "xzf", str(tgz), "-C", str(QR_SCANNER)], check=True)
    return exe, worker


def as_text(data, charsets=None):
    """Bytes as text: by the given charset runs, else UTF-8, Shift JIS or
    ISO-8859-1, whichever decodes."""
    if charsets:
        return "".join(data[a:b].decode(cs, "replace") for cs, a, b in charsets)
    for cs in ("utf-8", "shift_jis"):
        try:
            return data.decode(cs)
        except UnicodeDecodeError:
            pass
    return data.decode("latin1")


def run_lines(args, paths, parse):
    """Runs a PGM driver over paths in chunks; parse(line) -> (file, result or None, ms)."""
    results, times = defaultdict(list), {}
    for i in range(0, len(paths), 200):
        out = subprocess.run(args + [str(p) for p in paths[i:i + 200]], check=True, capture_output=True,
                             text=True).stdout
        for line in out.splitlines():
            file, res, ms = parse(line)
            times[file] = ms
            if res is not None:
                results[file].append(res)
    return results, times


def qr_ours(paths, harder):
    def parse(line):
        file, fmt, text, ms = line.split("\t")
        if fmt != "qr_code" or not text.startswith("q:"):
            return file, None, float(ms)
        _, runs, hexed = text.split(":", 2)
        data = bytes.fromhex(hexed)
        charsets = [(cs, int(a), int(b)) for cs, a, b in (r.split(",") for r in runs.split(";") if r)]
        return file, as_text(data, charsets), float(ms)
    exe = [str(EXAMPLES / "decode_pgm")] + (["--harder"] if harder else [])
    return run_lines(exe, paths, parse)


def qr_quirc(paths, exe):
    def parse(line):
        file, hexed, ms = line.split("\t")
        return file, (None if hexed == "-" else as_text(bytes.fromhex(hexed))), float(ms)
    return run_lines([str(exe)], paths, parse)


def qr_scanner(paths, worker, invert):
    def parse(line):
        file, hexed, ms = line.split("\t")
        return file, (None if hexed == "-" else bytes.fromhex(hexed).decode("utf-8")), float(ms)
    return run_lines(["node", str(ROOT / "bench" / "qr_scanner.mjs"), str(worker)] + (["--invert"] if invert else []),
                     paths, parse)


def qr_zxing(path, fast):
    img = Image.open(path).convert("L")
    t = time.perf_counter()
    opts = dict(formats=zxingcpp.BarcodeFormat.QRCode, text_mode=zxingcpp.TextMode.Plain)
    if fast:
        opts.update(try_rotate=False, try_downscale=False, try_invert=False)
    found = zxingcpp.read_barcodes(img, **opts)
    ms = (time.perf_counter() - t) * 1000
    return [b.text for b in found], ms


def qr_run_all(items, group_name):
    """items: (path, [expected texts], group). An image counts when every
    expected text is among the decoder's results; a result that is none of
    them is wrong."""
    exe, worker = qr_tools()
    paths = [p for p, *_ in items]
    modes = []
    for harder in (False, True):
        res, times = qr_ours(paths, harder)
        modes.append((f"limetools{' try_harder' if harder else ''}", res, times))
    for fast in (True, False):
        res, times = {}, {}
        for p in paths:
            res[str(p)], times[str(p)] = qr_zxing(p, fast)
        modes.append((f"zxing-cpp{' fast' if fast else ' default'}", res, times))
    res, times = qr_quirc(paths, exe)
    modes.append(("quirc", res, times))
    for invert in (False, True):
        res, times = qr_scanner(paths, worker, invert)
        modes.append((f"qr-scanner{' both' if invert else ''}", res, times))
    groups = []
    for _, _, g in items:
        if g not in groups:
            groups.append(g)
    rows = []
    for g in groups:
        sel = [it for it in items if it[2] == g]
        cells = []
        for _, res, _ in modes:
            ok = sum(1 for p, want, _ in sel if all(w in res.get(str(p), []) for w in want))
            cells.append(f"{100 * ok / len(sel):.0f}%")
        rows.append((f"{g} ({len(sel)})", cells))
    table(rows, [m[0] for m in modes], f"QR decode rate by {group_name} ({len(items)} images)")
    print()
    for name, res, times in modes:
        ok = sum(1 for p, want, _ in items if all(w in res.get(str(p), []) for w in want))
        wrong = sum(1 for p, want, _ in items for r in res.get(str(p), []) if r not in want)
        ms = sorted(times.values())
        print(f"- {name}: {ok}/{len(items)} ({100 * ok / len(items):.1f}%), {wrong} wrong, "
              f"median {ms[len(ms) // 2]:.2f} ms, mean {sum(ms) / len(ms):.2f} ms")


def qr_synthetic(n):
    d = OUT / "qr-synthetic"
    d.mkdir(parents=True, exist_ok=True)
    subprocess.run([str(EXAMPLES / "qr_rates"), "--n", str(n), "--write", str(d)], check=True,
                   stdout=subprocess.DEVNULL)
    items = []
    for line in (d / "manifest.tsv").read_text().splitlines():
        f, _, hexes, cond, charsets = line.split("\t")
        want = [bytes.fromhex(h).decode(cs) for h, cs in zip(hexes.split(","), charsets.split(","))]
        items.append((d / f, want, cond))
    qr_run_all(items, "condition")


def expected_text(img):
    """The text zxing-cpp's test suite expects for a sample: from
    `<stem>.txt` or `<stem>.toml` (TextPlain), or the same for the stem up
    to its last '-' (a series of photos of one code); '!' marks are
    dropped."""
    stem = img.stem.rstrip("!")
    for name in (stem, stem.rsplit("-", 1)[0] if "-" in stem else None):
        if not name:
            continue
        txt = img.with_name(name + ".txt")
        if txt.exists():
            return txt.read_bytes().decode("utf-8", "replace")
        toml = img.with_name(name + ".toml")
        if toml.exists():
            for line in toml.read_text("utf-8", "replace").splitlines():
                if line.startswith("TextPlain"):
                    return json.loads(line.split("=", 1)[1].strip())
    return None


def qr_samples():
    """zxing-cpp's QR test photographs (Apache-2.0), fetched into
    bench/samples, never committed."""
    repo = SAMPLES / "zxing-cpp"
    if not repo.exists():
        SAMPLES.mkdir(parents=True, exist_ok=True)
        subprocess.run(["git", "clone", "--depth", "1", "--filter=blob:none", "--sparse",
                        "https://github.com/zxing-cpp/zxing-cpp.git", str(repo)], check=True)
        subprocess.run(["git", "-C", str(repo), "sparse-checkout", "set", "test/samples"], check=True)
    base = repo / "test" / "samples"
    pgm = OUT / "qr-samples"
    pgm.mkdir(parents=True, exist_ok=True)
    items = []
    for folder in sorted(base.iterdir()):
        if not folder.name.startswith("qrcode-"):
            continue
        for img in sorted(folder.iterdir()):
            if img.suffix.lower() not in (".png", ".jpg", ".jpeg", ".gif", ".webp"):
                continue
            text = expected_text(img)
            if text is None:
                continue
            out = pgm / f"{folder.name}-{img.stem}.pgm"
            if not out.exists():
                Image.open(img).convert("L").save(out)
            items.append((out, [text], folder.name))
    qr_run_all(items, "sample folder")


if __name__ == "__main__":
    what = sys.argv[1] if len(sys.argv) > 1 else "synthetic"
    n = int(sys.argv[sys.argv.index("--n") + 1]) if "--n" in sys.argv else 40
    if what == "synthetic":
        synthetic(n)
    elif what == "qr-synthetic":
        qr_synthetic(n)
    elif what == "qr-samples":
        qr_samples()
    else:
        samples()
