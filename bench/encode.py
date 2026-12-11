#!/usr/bin/env python3
"""Test-time check of limetools' barcode encoder with zxing-cpp: every
symbol `examples/encode_set.rs` writes (all QR versions and levels, masks,
segment mixes with Kanji and ECI; every 1D format with random content and
options) must read back with zxing-cpp as the text it was written from.

Never shipped and never a dependency of the module.

  python3 -m venv .venv && .venv/bin/pip install zxing-cpp pillow
  cargo run --release -p limetools-barcode --example encode_set -- bench/out/encode
  .venv/bin/python bench/encode.py [bench/out/encode]

Prints the count read correctly per format and every mismatch; exits 1 on
any mismatch.
"""

import sys
from collections import Counter
from pathlib import Path

import zxingcpp
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
FORMATS = {
    "qr_code": "QRCode", "ean_13": "EAN13", "ean_8": "EAN8", "upc_a": "UPCA", "upc_e": "UPCE",
    "code_128": "Code128", "code_39": "Code39", "itf": "ITF", "codabar": "Codabar",
}


def full_ascii(text):
    """Code 39 Full ASCII pairs decoded (zxing-cpp may report either form)."""
    out, i = [], 0
    while i < len(text):
        c = text[i]
        if c in "$%/+" and i + 1 < len(text):
            n = text[i + 1]
            if c == "$" and "A" <= n <= "Z":
                out.append(chr(ord(n) - 64))
            elif c == "%" and "A" <= n <= "E":
                out.append(chr(ord(n) - 38))
            elif c == "%" and "F" <= n <= "J":
                out.append(chr(ord(n) - 11))
            elif c == "%" and "K" <= n <= "O":
                out.append(chr(ord(n) + 16))
            elif c == "%" and "P" <= n <= "T":
                out.append(chr(ord(n) + 43))
            elif c == "%" and n == "U":
                out.append("\0")
            elif c == "%" and n == "V":
                out.append("@")
            elif c == "%" and n in "WXYZ":
                out.append("`" if n == "W" else "\x7f")
            elif c == "/" and "A" <= n <= "O":
                out.append(chr(ord(n) - 32))
            elif c == "/" and n == "Z":
                out.append(":")
            elif c == "+" and "A" <= n <= "Z":
                out.append(chr(ord(n) + 32))
            else:
                out.append(c)
                i += 1
                continue
            i += 2
        else:
            out.append(c)
            i += 1
    return "".join(out)


def upce_expand(t):
    """UPC-E's eight digits as the UPC-A's twelve."""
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


def accept(fmt, want, got):
    """zxing-cpp's text for the symbol written from `want`: Codabar with
    its start and stop letters, Code 39 perhaps Full ASCII decoded, UPC-A
    and UPC-E in their 13-digit EAN form."""
    if got == want:
        return True
    if fmt == "codabar" and len(got) >= 2 and got[0] in "ABCD" and got[-1] in "ABCD":
        return got[1:-1] == want
    if fmt == "code_39":
        return got == full_ascii(want)
    if fmt == "upc_a":
        return got == "0" + want
    if fmt == "upc_e":
        return got.lstrip("0") == upce_expand(want).lstrip("0")
    return False


def main():
    d = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "bench" / "out" / "encode"
    rows = [line.split("\t") for line in (d / "manifest.tsv").read_text().splitlines() if line]
    ok, total = Counter(), Counter()
    bad = []
    for file, fmt, hexed, details in rows:
        want = bytes.fromhex(hexed).decode("utf-8")
        img = Image.open(d / file).convert("L")
        fmts = getattr(zxingcpp.BarcodeFormat, FORMATS[fmt])
        found = zxingcpp.read_barcodes(img, formats=fmts, text_mode=zxingcpp.TextMode.Plain)
        total[fmt] += 1
        texts = [b.text for b in found]
        if len(found) == 1 and accept(fmt, want, texts[0]):
            ok[fmt] += 1
        else:
            bad.append(f"{file} ({details}): want {want[:60]!r}, zxing-cpp read {[t[:60] for t in texts]}")
    print(f"zxing-cpp {getattr(zxingcpp, '__version__', '')}".strip())
    print("\n| format | read | of |\n|---|--:|--:|")
    for fmt in FORMATS:
        if total[fmt]:
            print(f"| {fmt} | {ok[fmt]} | {total[fmt]} |")
    for b in bad:
        print("MISMATCH", b)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
