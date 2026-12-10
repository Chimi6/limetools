"""Checks imagefx's PNG, APNG and GIF files (from oracle.mjs) with Pillow,
an independent decoder: every frame, composited, must equal the RGBA
oracle.mjs expected (fully transparent pixels compare equal whatever their
colour bytes; Pillow does not keep those for GIF). Frames that imagefx
merged into a longer delay are compared by timeline.

    python3 -I bench/anim/oracle.py out-dir
"""

import json
import sys
from pathlib import Path

from PIL import Image


def norm(b):
    out = bytearray(b)
    for i in range(0, len(out), 4):
        if out[i + 3] == 0:
            out[i : i + 4] = b"\0\0\0\0"
    return bytes(out)


def timeline(frames, delays):
    out = []
    for f, d in zip(frames, delays):
        out.extend([f] * max(1, round(d / 20)))
    return out


def main(d):
    d = Path(d)
    cases = json.loads((d / "cases.json").read_text())
    failed = 0
    for c in cases:
        w, h, n = c["width"], c["height"], c["frames"]
        raw = (d / (c["name"] + ".rgba")).read_bytes()
        size = w * h * 4
        want = [norm(raw[i * size : (i + 1) * size]) for i in range(n)]
        im = Image.open(d / c["name"])
        got, delays = [], []
        for k in range(getattr(im, "n_frames", 1)):
            im.seek(k)
            got.append(norm(im.convert("RGBA").tobytes()))
            delays.append(im.info.get("duration", 0))
        if n == 1:
            ok = len(got) == 1 and got[0] == want[0]
        else:
            ok = timeline(got, delays) == timeline(want, c["delays"])
        print(("ok  " if ok else "FAIL"), c["name"], f"{len(got)} frames")
        failed += not ok
    print(f"{len(cases) - failed}/{len(cases)} agree with Pillow")
    sys.exit(1 if failed else 0)


main(sys.argv[1])
