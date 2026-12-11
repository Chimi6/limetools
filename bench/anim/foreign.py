"""Writes GIFs, PNGs and APNGs with Pillow and ImageMagick (other encoders:
interlacing, 16-bit and grey PNGs, APNG disposal and blend operations, GIF
disposal) and the RGBA Pillow decodes from each, for foreign.mjs to check
imagefx's decoder against.

Three Pillow behaviours differ from the APNG and PNG specifications (and
browsers), so the cases avoid them: Pillow draws an APNG frame "over" with
`paste`, which blends the alpha channel itself (alpha 100 over 100 gives
100, not the specification's 160), so translucent pixels are only used
with "source" blending; Pillow lists an APNG's hidden default image as
frame 0, so that case drops it from the expectation; and Pillow clamps
16-bit grey to 255 instead of scaling it, so 16-bit PNGs come from
ImageMagick (read by Pillow as 8-bit RGBA, scaled).

    python3 -I bench/anim/foreign.py out-dir
"""

import json
import shutil
import subprocess
import sys
from pathlib import Path

from PIL import Image

d = Path(sys.argv[1])
d.mkdir(parents=True, exist_ok=True)
cases = []


def frames(w, h, n, mode="RGBA", translucent=True):
    out = []
    for t in range(n):
        im = Image.new("RGBA", (w, h), (0, 0, 0, 0))
        px = im.load()
        for y in range(h):
            for x in range(w):
                if y > h - 4:
                    px[x, y] = ((x * 40 + t * 30) % 256, 90, 200, 255)
                if t * 2 <= x < t * 2 + 6 and 3 < y < 10:
                    px[x, y] = (230, 50 + t * 20, 60, 255 if mode == "RGBA" else 255)
                if mode == "RGBA" and translucent and y == 11 and t * 2 <= x < t * 2 + 6:
                    px[x, y] = (0, 0, 0, 100)
        out.append(im if mode == "RGBA" else im.convert(mode))
    return out


def record(name, skip_first=False):
    im = Image.open(d / name)
    data = b""
    delays = []
    n = getattr(im, "n_frames", 1)
    for k in range(1 if skip_first else 0, n):
        im.seek(k)
        data += im.convert("RGBA").tobytes()
        delays.append(im.info.get("duration", 0))
    (d / (name + ".rgba")).write_bytes(data)
    cases.append({"name": name, "width": im.width, "height": im.height, "frames": len(delays), "delays": delays})


fs = frames(24, 16, 6)
opaque = frames(24, 16, 6, translucent=False)
for disposal in (0, 1, 2):
    for blend in (0, 1):
        name = f"pillow-d{disposal}-b{blend}.png"
        fs = opaque if blend else frames(24, 16, 6)
        fs[0].save(d / name, save_all=True, append_images=fs[1:], duration=[70, 80, 90, 100, 110, 120], loop=2, disposal=disposal, blend=blend)
        record(name)
name = "pillow-default-image.png"
fs[0].save(d / name, save_all=True, append_images=fs[1:], duration=100, default_image=True)
record(name, skip_first=True)
for disposal in (1, 2, 3):
    name = f"pillow-d{disposal}.gif"
    fs[0].save(d / name, save_all=True, append_images=fs[1:], duration=[40, 60, 80, 100, 120, 140], loop=0, disposal=disposal, transparency=0, optimize=False)
    record(name)
name = "pillow-rgb.gif"
rgb = frames(30, 20, 4, "RGB")
rgb[0].save(d / name, save_all=True, append_images=rgb[1:], duration=100, interlace=True)
record(name)
# Still PNGs: every Pillow mode, and interlaced ones from ImageMagick.
base = frames(37, 23, 1)[0]
for mode in ("1", "L", "LA", "P", "RGB", "RGBA"):
    name = f"pillow-{mode}.png"
    base.convert(mode).save(d / name)
    record(name)
magick = shutil.which("magick")
if magick:
    src = d / "pillow-RGBA.png"
    for opts, name in [
        (["-interlace", "PNG"], "magick-interlaced.png"),
        (["-interlace", "PNG", "-depth", "16"], "magick-interlaced-16.png"),
        (["-colors", "16", "-interlace", "PNG"], "magick-palette-interlaced.png"),
        (["-colorspace", "Gray", "-depth", "4"], "magick-gray4.png"),
        (["-colorspace", "Gray", "-depth", "2", "-interlace", "PNG"], "magick-gray2-interlaced.png"),
        (["-interlace", "GIF"], "magick-interlaced.gif"),
    ]:
        subprocess.run([magick, str(src), *opts, str(d / name)], check=True)
        record(name)
(d / "cases.json").write_text(json.dumps(cases, indent=1))
print(f"{len(cases)} files in {d}")
