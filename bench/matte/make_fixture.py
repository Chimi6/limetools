#!/usr/bin/env python3
"""Writes the smoke test's model fixture (test time only; its output is
committed in wasm/matte/fixtures/ so CI needs no Python).

A miniature of IS-Net with random weights, built in PyTorch: a stride-2
stem, a residual U-block (pooling, dilated convolutions, bilinear
resizes to the skip's size, concatenations, an addition) and a side
output resized to the input with a sigmoid. It is exported to ONNX and
converted to fp16 the way IMG.LY's isnet_fp16 was (onnxconverter-common:
fp16 graph, fp32 input and output, resizes kept in fp32), so the
converter meets the same Cast/Shape/Slice glue. onnxruntime's output on
a 64x64 picture is the reference.

  python3 bench/matte/make_fixture.py wasm/matte/fixtures
Needs torch, onnx, onnxruntime, onnxconverter-common, numpy.
"""

import sys
from pathlib import Path

import numpy as np
import onnx
import onnxruntime as ort
import torch
import torch.nn as nn
import torch.nn.functional as F
from onnxconverter_common import float16


def cbr(i, o, d=1, s=1):
    return nn.Sequential(nn.Conv2d(i, o, 3, s, d, dilation=d), nn.ReLU())


def up_like(x, like):
    return F.interpolate(x, size=like.shape[2:], mode="bilinear", align_corners=False)


class Tiny(nn.Module):
    def __init__(self):
        super().__init__()
        self.stem = nn.Conv2d(3, 16, 3, 2, 1)
        self.cin = cbr(16, 16)
        self.c1 = cbr(16, 8)
        self.c2 = cbr(8, 8)
        self.c3 = cbr(8, 8)
        self.c4 = cbr(8, 8, d=2)
        self.c3d = cbr(16, 8)
        self.c2d = cbr(16, 8)
        self.c1d = cbr(16, 16)
        self.side = nn.Conv2d(16, 1, 3, 1, 1)

    def forward(self, x):
        h = self.stem(x)
        hx = self.cin(h)
        h1 = self.c1(hx)
        h2 = self.c2(F.max_pool2d(h1, 2, 2))
        h3 = self.c3(F.max_pool2d(h2, 2, 2))
        h4 = self.c4(h3)
        d3 = self.c3d(torch.cat([h4, h3], 1))
        d2 = self.c2d(torch.cat([up_like(d3, h2), h2], 1))
        d1 = self.c1d(torch.cat([up_like(d2, h1), h1], 1))
        s = self.side(d1 + hx)
        return torch.sigmoid(up_like(s, x))


def main():
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    torch.manual_seed(20261210)
    m = Tiny().eval()
    with torch.no_grad():
        m.side.weight.mul_(40)  # a mask that spans 0..1, not hovering at 0.5
        for p in m.parameters():
            p.copy_(p.half().float())  # fp16-exact, as the converted file holds
    x = torch.zeros(1, 3, 64, 64)
    path32 = out / "tiny-fp32.onnx"
    torch.onnx.export(m, x, path32, opset_version=17, dynamo=False, input_names=["input"], output_names=["output"])
    model = onnx.load(path32)
    model16 = float16.convert_float_to_float16(model, keep_io_types=True, op_block_list=["Resize"])
    onnx.save(model16, out / "tiny.onnx")
    path32.unlink()

    # A 64x64 picture: the model's own size, so IMG.LY's resize is the identity.
    yy, xx = np.mgrid[0:64, 0:64]
    rgba = np.zeros((64, 64, 4), np.uint8)
    blob = ((xx - 30) ** 2 / 300 + (yy - 36) ** 2 / 500) < 1
    rgba[..., 0] = np.where(blob, 210, 30 + 3 * xx)
    rgba[..., 1] = np.where(blob, 70, 40 + 2 * yy)
    rgba[..., 2] = np.where(blob, 40, (xx * yy) % 200)
    rgba[..., 3] = 255
    (out / "tiny-input.rgba").write_bytes(rgba.tobytes())
    inp = ((rgba[..., :3].astype(np.float64) - 128) / 256).astype(np.float32).transpose(2, 0, 1)[None].copy()
    s = ort.InferenceSession(str(out / "tiny.onnx"), providers=["CPUExecutionProvider"])
    y = s.run(None, {"input": inp})[0]
    y.astype("<f4").tofile(out / "tiny-ort.f32")
    print("tiny.onnx", (out / "tiny.onnx").stat().st_size, "bytes; output range", float(y.min()), float(y.max()))


if __name__ == "__main__":
    main()
