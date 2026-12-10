// Proves both builds of the module under node, through the loader the
// pages use: converts the fixture (a miniature IS-Net in IMG.LY's fp16
// ONNX layout, fixtures/tiny.onnx) with convert.mjs, runs it on one and on
// several threads and checks the output against onnxruntime's
// (fixtures/tiny-ort.f32), and that every build and thread count gives the
// same bytes; then progress, cancelling (threaded and one-thread), errors.
//   node wasm/matte/smoke.mjs THREADS.wasm SINGLE.wasm
import { readFileSync } from "node:fs";
import { Matte } from "./matte.js";
import { convertOnnx } from "./convert.mjs";

const [threadsPath, singlePath] = process.argv.slice(2);
const threadsWasm = readFileSync(threadsPath);
const singleWasm = readFileSync(singlePath);
const fixtures = new URL("./fixtures/", import.meta.url);
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
};
const cargoVersion = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];

// The converter.
const { bytes: model, info } = convertOnnx(readFileSync(new URL("tiny.onnx", fixtures)));
check(info.trainSize === 64 && info.convs === 10 && info.parameters === 10465, `convert info ${JSON.stringify(info)}`);
check(convertOnnx(readFileSync(new URL("tiny.onnx", fixtures))).bytes.every((b, i) => b === model[i]), "conversion is deterministic");
let refused = "";
try {
  convertOnnx(new Uint8Array([8, 1, 18, 3, 1, 2, 3]));
} catch (e) {
  refused = e.message;
}
check(/no graph|truncated|protobuf/.test(refused), `a non-model is refused: ${refused}`);

const rgba = new Uint8Array(readFileSync(new URL("tiny-input.rgba", fixtures)));
const ortBytes = readFileSync(new URL("tiny-ort.f32", fixtures));
const ortOut = new Float32Array(ortBytes.buffer.slice(ortBytes.byteOffset, ortBytes.byteOffset + ortBytes.length));
const picture = { data: rgba, width: 64, height: 64 };
// A picture that is resized on the way in and out.
const big = { width: 150, height: 97, data: new Uint8Array(150 * 97 * 4) };
for (let i = 0; i < big.data.length; i++) big.data[i] = (i * 2654435761) >>> 24;

const runs = [];
for (const [name, threads] of [["single", 1], ["threads", 2], ["threads", 4], ["threads", 7]]) {
  const m = await Matte.load(name === "single" ? singleWasm : threadsWasm, { threads, fallback: singleWasm });
  check(m.version === cargoVersion, `version ${m.version} vs Cargo.toml ${cargoVersion}`);
  check(m.module === (threads === 1 ? "matte.wasm" : "matte-threads.wasm") && m.threads === threads, `${name} ${threads}: module ${m.module} threads ${m.threads}`);
  const loaded = await m.loadModel(model);
  check(loaded.parameters === 10465 && loaded.threads === threads, `loaded ${JSON.stringify(loaded)}`);
  const progress = [];
  const r = await m.run(picture, { raw: true, onProgress: (p) => progress.push(p.done / p.total) });
  let max = 0;
  for (let i = 0; i < ortOut.length; i++) max = Math.max(max, Math.abs(r.raw[i] - ortOut[i]));
  check(max < 1e-4, `${name} ${threads}: max difference from onnxruntime ${max}`);
  check(r.mask.length === 64 * 64, "mask size");
  check(progress.length > 0 && progress.every((v, i) => i === 0 || v >= progress[i - 1]) && progress.at(-1) === 1, `progress ${progress}`);
  const rb = await m.run(big);
  check(rb.mask.length === 150 * 97 && rb.width === 150, "resized mask size");
  runs.push({ name, threads, raw: r.raw, mask: r.mask, big: rb.mask });

  // Errors: bad pixels, a size too small for the model, a bad model (then a good one again).
  let threw = false;
  try {
    await m.run({ data: new Uint8Array(10), width: 64, height: 64 });
  } catch (e) {
    threw = e instanceof RangeError;
  }
  check(threw, "wrong pixel count throws RangeError");
  threw = false;
  try {
    await m.run(picture, { size: 2 });
  } catch (e) {
    threw = /too small/.test(e.message);
  }
  check(threw, "a size too small for the model is refused");
  threw = false;
  try {
    await m.loadModel(new Uint8Array(100));
  } catch (e) {
    threw = /refused/.test(e.message);
  }
  check(threw, "a bad model is refused");
  await m.loadModel(model);

  // Cancelling: the run rejects with an AbortError and the next one works.
  const ac = new AbortController();
  let aborted = false;
  try {
    await m.run(picture, { signal: ac.signal, onProgress: () => ac.abort() });
  } catch (e) {
    aborted = e.name === "AbortError";
  }
  check(aborted, `${name} ${threads}: abort rejects with AbortError`);
  const again = await m.run(picture);
  check(again.mask.every((v, i) => v === r.mask[i]), `${name} ${threads}: a run after a cancel gives the same mask`);
  m.close();
}
// Every build and thread count: the same bytes.
const first = runs[0];
for (const r of runs.slice(1)) {
  check(r.raw.every((v, i) => v === first.raw[i]), `${r.name} ${r.threads}: raw output differs from one thread`);
  check(r.mask.every((v, i) => v === first.mask[i]) && r.big.every((v, i) => v === first.big[i]), `${r.name} ${r.threads}: mask differs`);
}
let fg = 0;
for (const v of first.mask) fg += v >= 128;
check(fg > 0 && fg < 64 * 64, `the fixture's mask has foreground and background (${fg})`);

if (failures.length) {
  console.error(`smoke test failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log(`smoke test passed (converter, ${runs.length} configurations, onnxruntime agreement, cancel, errors)`);
process.exit(0);
