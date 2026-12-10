#!/usr/bin/env python3
"""Synthetic test pictures for the matte module (test time only).

Every picture is drawn here from a seed: backgrounds (gradients, blurred
noise, stripes, bokeh), and in front of them shaded objects (figures with
a head and shoulders, blobs, boxes and cylinders, thin strands like hair
or fur, text), with soft shadows and sensor noise. They are ours (made by
this script, no photographs), so they can be published with results.

  python3 bench/matte/make_images.py OUT_DIR [--n 24]

Writes OUT_DIR/NN-WIDTHxHEIGHT.png and the same pixels as .rgba (raw RGBA).
Needs numpy and Pillow.
"""

import argparse
import math
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

SIZES = [
    (1024, 1024), (640, 480), (1500, 1000), (800, 1200), (2000, 1500),
    (333, 517), (1280, 720), (720, 1280), (1000, 1000), (1600, 900),
    (512, 512), (2048, 1365),
]


def background(rng, w, h):
    kind = rng.integers(5)
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    c0 = rng.uniform(0, 255, 3)
    c1 = rng.uniform(0, 255, 3)
    if kind == 0:  # linear gradient
        a = rng.uniform(0, 2 * math.pi)
        t = (xx * math.cos(a) + yy * math.sin(a))
        t = (t - t.min()) / (t.max() - t.min() + 1e-6)
    elif kind == 1:  # radial
        cx, cy = rng.uniform(0, w), rng.uniform(0, h)
        t = np.sqrt((xx - cx) ** 2 + (yy - cy) ** 2)
        t = t / (t.max() + 1e-6)
    elif kind == 2:  # blurred noise (foliage, walls)
        small = rng.uniform(0, 1, (max(2, h // 24), max(2, w // 24)))
        t = np.asarray(Image.fromarray((small * 255).astype(np.uint8)).resize((w, h), Image.BICUBIC), np.float32) / 255
    elif kind == 3:  # stripes
        p = rng.uniform(8, 60)
        t = 0.5 + 0.5 * np.sin(xx / p + yy / (p * rng.uniform(0.5, 3)))
    else:  # bokeh
        img = Image.new("RGB", (w, h), tuple(int(v) for v in c0 * 0.4))
        d = ImageDraw.Draw(img)
        for _ in range(40):
            r = rng.uniform(10, max(w, h) / 8)
            x, y = rng.uniform(0, w), rng.uniform(0, h)
            col = tuple(int(v) for v in rng.uniform(60, 255, 3))
            d.ellipse([x - r, y - r, x + r, y + r], fill=col)
        img = img.filter(ImageFilter.GaussianBlur(max(w, h) / 80))
        return np.asarray(img, np.float32)
    return c0 * (1 - t[..., None]) + c1 * t[..., None]


def shaded(rng, w, h, mask):
    """Fills a mask with a lit, textured colour."""
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    base = rng.uniform(20, 235, 3)
    lx, ly = rng.uniform(-1, 1, 2)
    light = 0.75 + 0.25 * np.tanh(((xx / w - 0.5) * lx + (yy / h - 0.5) * ly) * 4)
    tex = rng.normal(0, 1, (max(2, h // 8), max(2, w // 8)))
    tex = np.asarray(Image.fromarray(((tex * 20) + 128).clip(0, 255).astype(np.uint8)).resize((w, h), Image.BILINEAR), np.float32) - 128
    col = base[None, None, :] * light[..., None] + tex[..., None] * 0.5
    return col, mask


def figure(rng, w, h):
    m = Image.new("L", (w, h), 0)
    d = ImageDraw.Draw(m)
    cx = rng.uniform(0.35, 0.65) * w
    s = rng.uniform(0.5, 0.9) * min(w, h)
    head = s * 0.16
    top = h - s * 1.0
    d.ellipse([cx - head, top, cx + head, top + head * 2.3], fill=255)
    d.rounded_rectangle([cx - head * 0.45, top + head * 2.0, cx + head * 0.45, top + head * 2.8], radius=head * 0.2, fill=255)
    d.rounded_rectangle([cx - s * 0.33, top + head * 2.6, cx + s * 0.33, h + 10], radius=s * 0.12, fill=255)
    # hair: thin strands around the head
    for _ in range(int(rng.integers(0, 120))):
        a = rng.uniform(math.pi * 0.9, math.pi * 2.1)
        r0 = head * 1.0
        r1 = head * rng.uniform(1.05, 1.5)
        x0, y0 = cx + r0 * math.cos(a), top + head * 1.1 + r0 * 1.1 * math.sin(a)
        x1, y1 = cx + r1 * math.cos(a), top + head * 1.1 + r1 * 1.15 * math.sin(a)
        d.line([x0, y0, x1, y1], fill=255, width=1)
    return m


def blob(rng, w, h):
    m = Image.new("L", (w, h), 0)
    d = ImageDraw.Draw(m)
    cx, cy = rng.uniform(0.3, 0.7) * w, rng.uniform(0.3, 0.7) * h
    r = rng.uniform(0.15, 0.35) * min(w, h)
    k = int(rng.integers(3, 9))
    ph = rng.uniform(0, 2 * math.pi, k)
    amp = rng.uniform(0, 0.25, k)
    pts = []
    for i in range(360):
        a = i / 360 * 2 * math.pi
        rr = r * (1 + sum(amp[j] * math.sin((j + 2) * a + ph[j]) for j in range(k)))
        pts.append((cx + rr * math.cos(a), cy + rr * math.sin(a)))
    d.polygon(pts, fill=255)
    return m


def product(rng, w, h):
    m = Image.new("L", (w, h), 0)
    d = ImageDraw.Draw(m)
    cx, cy = rng.uniform(0.35, 0.65) * w, rng.uniform(0.4, 0.6) * h
    bw, bh = rng.uniform(0.15, 0.3) * w, rng.uniform(0.2, 0.4) * h
    if rng.integers(2):
        d.rectangle([cx - bw, cy - bh, cx + bw, cy + bh], fill=255)
        d.polygon([(cx - bw, cy - bh), (cx - bw * 0.6, cy - bh * 1.3), (cx + bw * 1.4, cy - bh * 1.3), (cx + bw, cy - bh)], fill=255)
    else:
        d.rectangle([cx - bw, cy - bh, cx + bw, cy + bh], fill=255)
        d.ellipse([cx - bw, cy - bh - bw * 0.3, cx + bw, cy - bh + bw * 0.3], fill=255)
        d.ellipse([cx - bw, cy + bh - bw * 0.3, cx + bw, cy + bh + bw * 0.3], fill=255)
    return m


def text_logo(rng, w, h):
    m = Image.new("L", (w, h), 0)
    d = ImageDraw.Draw(m)
    try:
        font = ImageFont.load_default(size=int(min(w, h) * 0.18))
    except TypeError:
        font = ImageFont.load_default()
    d.text((w * 0.12, h * 0.38), "LIME", fill=255, font=font)
    return m


def picture(seed, w, h):
    rng = np.random.default_rng(seed)
    img = background(rng, w, h)
    kinds = [figure, blob, product, text_logo]
    n = 1 + int(rng.integers(0, 2))
    for _ in range(n):
        m = kinds[int(rng.integers(len(kinds)))](rng, w, h)
        # soft shadow
        sh = np.asarray(m.filter(ImageFilter.GaussianBlur(min(w, h) / 40)), np.float32) / 255
        dx, dy = int(rng.integers(-w // 40, w // 40 + 1)), int(rng.integers(0, h // 30 + 1))
        sh = np.roll(np.roll(sh, dy, 0), dx, 1)
        img = img * (1 - 0.45 * sh[..., None])
        edge = rng.uniform(0.3, 1.5)
        alpha = np.asarray(m.filter(ImageFilter.GaussianBlur(edge)), np.float32) / 255
        col, _ = shaded(rng, w, h, alpha)
        img = img * (1 - alpha[..., None]) + col * alpha[..., None]
    img = img + rng.normal(0, rng.uniform(1, 6), img.shape)
    rgb = img.clip(0, 255).astype(np.uint8)
    return np.concatenate([rgb, np.full((h, w, 1), 255, np.uint8)], 2)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--n", type=int, default=24)
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    for i in range(a.n):
        w, h = SIZES[i % len(SIZES)]
        rgba = picture(1000 + i, w, h)
        name = f"{i:02d}-{w}x{h}"
        Image.fromarray(rgba, "RGBA").save(out / f"{name}.png")
        (out / f"{name}.rgba").write_bytes(rgba.tobytes())
        print(name)


if __name__ == "__main__":
    main()
