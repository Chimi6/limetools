// Accuracy of the matte module against onnxruntime-web (test time only).
//
//   node bench/matte/accuracy.mjs MODEL.onnx MODEL.matte IMAGES_DIR ORT_DIST [--threads N]
//
// MODEL.onnx is IMG.LY's isnet_fp16 reassembled, MODEL.matte its
// conversion (wasm/matte/convert.mjs), IMAGES_DIR the .rgba files of
// make_images.py, ORT_DIST onnxruntime-web's dist/ folder (1.21 is what
// @imgly/background-removal 1.7 uses). For each picture, the reference is
// IMG.LY's pipeline exactly (its resize, normalisation and byte conversion,
// copied below from @imgly/background-removal 1.7.0's dist/index.mjs) with
// onnxruntime-web running the model; the module runs the same picture.
// Prints, per picture and overall, the model output's max and mean
// absolute difference and IoU at 0.5, and the final mask's.

import { readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";

const [onnxPath, mattePath, dir, ortDist] = process.argv.slice(2);
const threads = Number(process.argv[process.argv.indexOf("--threads") + 1] || 8);
if (!ortDist) {
  console.error("usage: node accuracy.mjs MODEL.onnx MODEL.matte IMAGES_DIR ORT_DIST [--threads N]");
  process.exit(2);
}
const root = new URL("../../", import.meta.url);
const { Matte } = await import(new URL("wasm/matte/matte.js", root));

// --- IMG.LY 1.7.0's arithmetic (tensorResizeBilinear on HWC Uint8 data,
// tensorHWCtoBCHW with mean 128 / std 256, convertFloat32ToUint8).
function resizeBilinear(data, srcW, srcH, ch, newW, newH) {
  const out = new Uint8Array(newW * newH * ch);
  const scaleX = srcW / newW;
  const scaleY = srcH / newH;
  for (let y = 0; y < newH; y++) {
    for (let x = 0; x < newW; x++) {
      const srcX = x * scaleX;
      const srcY = y * scaleY;
      const x1 = Math.max(Math.floor(srcX), 0);
      const x2 = Math.min(Math.ceil(srcX), srcW - 1);
      const y1 = Math.max(Math.floor(srcY), 0);
      const y2 = Math.min(Math.ceil(srcY), srcH - 1);
      const dx = srcX - x1;
      const dy = srcY - y1;
      for (let c = 0; c < ch; c++) {
        const p1 = data[(y1 * srcW + x1) * ch + c];
        const p2 = data[(y1 * srcW + x2) * ch + c];
        const p3 = data[(y2 * srcW + x1) * ch + c];
        const p4 = data[(y2 * srcW + x2) * ch + c];
        out[(y * newW + x) * ch + c] = (1 - dx) * (1 - dy) * p1 + dx * (1 - dy) * p2 + (1 - dx) * dy * p3 + dx * dy * p4;
      }
    }
  }
  return out;
}
function hwcToBchw(rgba, w, h) {
  const stride = w * h;
  const f = new Float32Array(3 * stride);
  for (let i = 0, j = 0; i < rgba.length; i += 4, j++) {
    f[j] = (rgba[i] - 128) / 256;
    f[j + stride] = (rgba[i + 1] - 128) / 256;
    f[j + 2 * stride] = (rgba[i + 2] - 128) / 256;
  }
  return f;
}

const ort = await import(join(resolve(ortDist), "ort.wasm.mjs"));
ort.env.wasm.numThreads = threads;
ort.env.wasm.wasmPaths = resolve(ortDist) + "/";
const session = await ort.InferenceSession.create(readFileSync(onnxPath), { executionProviders: ["wasm"] });
const wt = new URL("target/matte/", root);
const matte = await Matte.load(readFileSync(new URL("wasm32-wasip1-threads/release/limetools_matte_wasm.wasm", wt)), {
  threads,
  fallback: readFileSync(new URL("wasm32-unknown-unknown/release/limetools_matte_wasm.wasm", wt)),
});
await matte.loadModel(readFileSync(mattePath));

function stats(a, b, scale, cut) {
  let max = 0;
  let sum = 0;
  let inter = 0;
  let union = 0;
  let differ = 0;
  for (let i = 0; i < a.length; i++) {
    const d = Math.abs(a[i] - b[i]) / scale;
    if (d > max) max = d;
    sum += d;
    if (d > 0) differ++;
    const pa = a[i] >= cut;
    const pb = b[i] >= cut;
    if (pa && pb) inter++;
    if (pa || pb) union++;
  }
  return { max, mean: sum / a.length, iou: union ? inter / union : 1, differ: differ / a.length };
}

const rows = [];
const files = readdirSync(dir).filter((f) => f.endsWith(".rgba")).sort();
for (const f of files) {
  const [, w, h] = f.match(/-(\d+)x(\d+)\.rgba$/).map(Number);
  const rgba = new Uint8Array(readFileSync(join(dir, f)));
  // Reference: IMG.LY's pipeline on onnxruntime-web.
  const t0 = performance.now();
  const small = resizeBilinear(rgba, w, h, 4, 1024, 1024);
  const input = new ort.Tensor("float32", hwcToBchw(small, 1024, 1024), [1, 3, 1024, 1024]);
  const out = (await session.run({ input })).output.data;
  const tOrt = performance.now() - t0;
  const maskSmall = new Uint8Array(out.length);
  for (let i = 0; i < out.length; i++) maskSmall[i] = out[i] * 255;
  const refMask = resizeBilinear(maskSmall, 1024, 1024, 1, w, h);
  // The module.
  const t1 = performance.now();
  const r = await matte.run({ data: rgba, width: w, height: h }, { raw: true });
  const tMatte = performance.now() - t1;
  const model = stats(r.raw, out, 1, 0.5);
  const mask = stats(r.mask, refMask, 255, 128);
  let fg = 0;
  for (const v of refMask) fg += v >= 128;
  rows.push({ f, model, mask, fg: fg / refMask.length, tOrt, tMatte });
  console.log(`${f.padEnd(18)} fg ${(fg / refMask.length).toFixed(3)} | output max ${model.max.toExponential(2)} mean ${model.mean.toExponential(2)} IoU ${model.iou.toFixed(5)} | mask max ${(mask.max * 255).toFixed(0)}/255 mean ${(mask.mean * 255).toFixed(4)}/255 IoU ${mask.iou.toFixed(5)} differ ${(mask.differ * 100).toFixed(2)}% | ort ${tOrt.toFixed(0)} ms, matte ${tMatte.toFixed(0)} ms`);
}
const agg = (k, s) => rows.reduce((m, r) => Math.max(m, r[k][s]), 0);
const avg = (k, s) => rows.reduce((m, r) => m + r[k][s], 0) / rows.length;
const minIou = (k) => rows.reduce((m, r) => Math.min(m, r[k].iou), 1);
console.log(`\n${rows.length} pictures, ${threads} threads`);
console.log(`model output: max abs diff ${agg("model", "max").toExponential(2)}, mean abs diff ${avg("model", "mean").toExponential(2)}, IoU@0.5 min ${minIou("model").toFixed(5)} mean ${avg("model", "iou").toFixed(5)}`);
console.log(`final mask:   max abs diff ${(agg("mask", "max") * 255).toFixed(0)}/255, mean abs diff ${(avg("mask", "mean") * 255).toFixed(4)}/255, IoU@128 min ${minIou("mask").toFixed(5)} mean ${avg("mask", "iou").toFixed(5)}, pixels differing ${(avg("mask", "differ") * 100).toFixed(3)}%`);
console.log(`time: ort ${(rows.reduce((a, r) => a + r.tOrt, 0) / rows.length).toFixed(0)} ms, matte ${(rows.reduce((a, r) => a + r.tMatte, 0) / rows.length).toFixed(0)} ms per picture (mean)`);
matte.close();
process.exit(0);
