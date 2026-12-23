#!/usr/bin/env node
// Turns a TensorFlow Lite network into the vision module's format
// (crates/vision/src/format.rs). fp16 weights are copied bit for bit, only
// moved to the order [out][in][row][column]. Same file in, same bytes out.
//
//   node convert.mjs magic_touch.tflite press.ltnet
//   (selfie_segmenter_landscape, blaze_face_short_range, blaze_face_full_range
//   and face_landmarks_detector, from inside face_landmarker.task, likewise)
//   import { convert } from "./convert.mjs"; const bytes = convert(tflite);
//
// Field numbers and enum values: LiteRT's tflite/converter/schema/schema.fbs
// (schema version 3). It reads what the networks of this module use, and
// stops with a message at anything else. MediaPipe's own operator, a
// transposed convolution with a bias, is read by its options' layout in
// mediapipe/util/tflite/operations/transpose_conv_bias.cc.
import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const OPS = { 0: "add", 2: "concat", 3: "conv", 4: "depthwise", 6: "dequantize", 14: "logistic", 17: "maxpool", 18: "mul", 19: "relu", 22: "reshape", 23: "resize", 32: "custom", 34: "pad", 40: "mean", 54: "prelu", 117: "hardswish" };
const DOUBLE = "Convolution2DTransposeBias";
/** Ops whose word 7 is an activation. */
const TAKES_ACT = new Set([1, 2, 3, 4, 12]);
const FLOAT32 = 0;
const FLOAT16 = 1;
const INT32 = 2;

function fail(what) {
  throw new Error(`cannot convert: ${what}`);
}

/** A reader of FlatBuffers tables. A read past the end throws a RangeError. */
function flat(bytes) {
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const u32 = (at) => v.getUint32(at, true);
  const field = (table, i) => {
    const vtable = table - v.getInt32(table, true);
    if (4 + 2 * i >= v.getUint16(vtable, true)) return 0;
    const offset = v.getUint16(vtable + 4 + 2 * i, true);
    return offset ? table + offset : 0;
  };
  const vector = (table, i) => {
    const f = field(table, i);
    if (!f) return [0, 0];
    const at = f + u32(f);
    return [at + 4, u32(at)];
  };
  return {
    root: () => u32(0),
    int: (t, i, or = 0) => (field(t, i) ? v.getInt32(field(t, i), true) : or),
    byte: (t, i, or = 0) => (field(t, i) ? v.getInt8(field(t, i)) : or),
    table: (t, i) => (field(t, i) ? field(t, i) + u32(field(t, i)) : 0),
    vector,
    text: (t, i) => { const [at, n] = vector(t, i); return new TextDecoder().decode(bytes.subarray(at, at + n)); },
    ints: (t, i) => { const [at, n] = vector(t, i); return Array.from({ length: n }, (_, k) => v.getInt32(at + 4 * k, true)); },
    tables: (t, i) => { const [at, n] = vector(t, i); return Array.from({ length: n }, (_, k) => at + 4 * k + u32(at + 4 * k)); },
  };
}

export function convert(tflite) {
  const f = flat(tflite);
  const model = f.root();
  if (f.int(model, 0) !== 3) fail("not a TensorFlow Lite file of version 3");
  const graphs = f.tables(model, 2);
  if (graphs.length !== 1) fail("more than one graph");
  const [graph] = graphs;
  const buffers = f.tables(model, 4);
  const codes = f.tables(model, 1).map((c) => ({ code: Math.max(f.byte(c, 0), f.int(c, 3)), custom: f.text(c, 1) }));
  const tensors = f.tables(graph, 0).map((t) => ({ shape: f.ints(t, 0), type: f.byte(t, 1), buffer: f.int(t, 2) }));
  const dataOf = (id) => {
    const [at, n] = f.vector(buffers[tensors[id].buffer] ?? fail("a missing buffer"), 0);
    if (!n) fail("a weight without data");
    return new DataView(tflite.buffer, tflite.byteOffset + at, n);
  };
  const [input, ...more] = f.ints(graph, 1);
  const outputs = f.ints(graph, 2);
  if (more.length || !outputs.length) fail("more than one input, or no output");
  const list = f.tables(graph, 3);
  /** How often each tensor is read. */
  const readers = new Map();
  for (const op of list) for (const t of f.ints(op, 1)) readers.set(t, (readers.get(t) ?? 0) + 1);

  /** fp16 tensors by the id of the tensor they are widened to. */
  const halves = new Map();
  /** This format's number of each tensor made so far. */
  const made = new Map([[input, 0]]);
  /** Tensors that are others in another shape, one after the other: only outputs may be. */
  const views = new Map();
  const ops = [];
  const weights = [];
  const four = (id) => { const s = tensors[id].shape; if (s.length !== 4 || s[0] !== 1) fail("a tensor that is not one picture"); return s; };
  const from = (id) => made.get(id) ?? fail("an op reads a tensor not made yet");
  const half = (id, shape) => {
    const source = halves.get(id) ?? fail("weights that are not fp16");
    const d = dataOf(source);
    const n = shape.reduce((a, b) => a * b, 1);
    if (d.byteLength !== 2 * n || tensors[id].shape.join() !== shape.join()) fail("weights of another size");
    return (i) => d.getUint16(2 * i, true);
  };
  const push = (values) => { const at = weights.length; for (const v of values) weights.push(v); return at; };

  const integers = (id) => { const d = dataOf(id); if (tensors[id].type !== INT32) fail("a list that is not of integers"); return Array.from({ length: d.byteLength / 4 }, (_, i) => d.getInt32(4 * i, true)); };

  for (const op of list) {
    const { code, custom } = codes[f.int(op, 0)];
    const name = OPS[code] ?? fail(`operator ${code}`);
    const ins = f.ints(op, 1);
    const [out] = f.ints(op, 2);
    const options = f.table(op, 4);
    const byte = (i) => (options ? f.byte(options, i) : 0);
    const int = (i, or) => (options ? f.int(options, i, or) : or);
    if (name === "dequantize") {
      if (tensors[ins[0]].type !== FLOAT16) fail("weights that are not fp16");
      halves.set(out, ins[0]);
      continue;
    }
    if (tensors[out].type !== FLOAT32) fail("an op that is not on float32");
    if (name === "relu" || name === "hardswish") {
      // Part of the op before it, when nothing else reads that op's tensor.
      const at = made.get(ins[0]);
      const before = ops[at - 1];
      if (!before || !TAKES_ACT.has(before[0]) || before[7] || readers.get(ins[0]) !== 1 || outputs.includes(ins[0])) fail(`${name} on its own`);
      before[7] = name === "relu" ? 1 : 3;
      made.set(out, at);
      continue;
    }
    if (name === "reshape") {
      views.set(out, [from(ins[0])]);
      continue;
    }
    if (name === "concat" && ins.every((i) => views.has(i))) {
      if (int(0, 0) !== 1 || byte(1)) fail("another kind of concatenation");
      views.set(out, ins.flatMap((i) => views.get(i)));
      continue;
    }
    const act = (value) => ({ 0: 0, 1: 1, 3: 2 })[value] ?? fail(`activation ${value}`);
    const [, h, w, c] = four(out);
    let words;
    if (name === "conv" || name === "depthwise") {
      const deep = name === "conv";
      const cin = four(ins[0])[3];
      const [first, k, kw, last] = tensors[ins[1]].shape;
      const shift = deep ? 0 : 1; // depthwise options have the multiplier in between
      const stride = int(1, 0);
      if (k !== kw || stride !== int(2, 0) || int(4 + shift, 1) !== 1 || int(5 + shift, 1) !== 1) fail("an uneven or dilated kernel");
      if (last !== cin || first !== (deep ? c : 1) || (!deep && (int(3, 0) !== 1 || c !== cin))) fail("a grouped convolution");
      const value = half(ins[1], [first, k, k, last]);
      const bias = half(ins[2] ?? fail("a convolution without bias"), [c]);
      const moved = function* () {
        for (let o = 0; o < c; o++) {
          for (let i = 0; i < (deep ? cin : 1); i++) {
            for (let t = 0; t < k * k; t++) yield value(deep ? (o * k * k + t) * cin + i : t * cin + o);
          }
        }
      };
      const at = push(moved());
      const biasAt = push(Array.from({ length: c }, (_, i) => bias(i)));
      words = [deep ? 1 : 2, from(ins[0]), 0, deep ? c : 0, k, stride, byte(0) === 0 ? 1 : 0, act(byte(3 + shift)), at, biasAt];
    } else if (name === "add" || name === "mul") {
      words = [name === "add" ? 3 : 4, from(ins[0]), from(ins[1]), 0, 0, 0, 0, act(byte(0)), 0, 0];
    } else if (name === "mean") {
      const axes = dataOf(ins[1]);
      if (tensors[ins[1]].type !== INT32 || axes.byteLength !== 8 || axes.getInt32(0, true) !== 1 || axes.getInt32(4, true) !== 2 || h !== 1 || w !== 1) fail("a mean over something else");
      words = [5, from(ins[0]), 0, 0, 0, 0, 0, 0, 0, 0];
    } else if (name === "logistic") {
      words = [6, from(ins[0]), 0, 0, 0, 0, 0, 0, 0, 0];
    } else if (name === "resize") {
      if (byte(2) || !byte(3)) fail("resizing without half-pixel centres");
      words = [7, from(ins[0]), 0, h, w, 0, 0, 0, 0, 0];
    } else if (name === "prelu") {
      const slope = half(ins[1], [1, 1, c]);
      words = [9, from(ins[0]), 0, 0, 0, 0, 0, 0, push(Array.from({ length: c }, (_, i) => slope(i))), 0];
    } else if (name === "pad") {
      const widths = integers(ins[1]);
      if (widths.length !== 8 || widths.slice(0, 7).some(Boolean)) fail("padding other than channels after");
      words = [10, from(ins[0]), 0, c, 0, 0, 0, 0, 0, 0];
    } else if (name === "maxpool") {
      const [, inH, inW] = four(ins[0]);
      if (int(1, 0) !== 2 || int(2, 0) !== 2 || int(3, 0) !== 2 || int(4, 0) !== 2 || byte(5) || inH !== 2 * h || inW !== 2 * w) fail("another kind of pooling");
      words = [11, from(ins[0]), 0, 0, 0, 0, 0, 0, 0, 0];
    } else if (name === "custom") {
      // TfLiteTransposeConvParams: padding (1 same, 2 valid; alike here), stride across, stride down.
      const [at, n] = f.vector(op, 5);
      const params = new DataView(tflite.buffer, tflite.byteOffset + at, n);
      const [, inH, inW, cin] = four(ins[0]);
      if (custom !== DOUBLE || n < 12 || params.getInt32(4, true) !== 2 || params.getInt32(8, true) !== 2 || h !== 2 * inH || w !== 2 * inW) fail(`operator ${custom}`);
      const value = half(ins[1], [c, 2, 2, cin]);
      const bias = half(ins[2] ?? fail("a transposed convolution without bias"), [c]);
      const moved = function* () {
        for (let o = 0; o < c; o++) for (let i = 0; i < cin; i++) for (let t = 0; t < 4; t++) yield value((o * 4 + t) * cin + i);
      };
      const wAt = push(moved());
      words = [12, from(ins[0]), 0, c, 0, 0, 0, 0, wAt, push(Array.from({ length: c }, (_, i) => bias(i)))];
    } else {
      if (ins.length !== 2 || int(0, 0) !== 3 || byte(1)) fail("another kind of concatenation");
      words = [8, from(ins[0]), from(ins[1]), 0, 0, 0, 0, 0, 0, 0];
    }
    ops.push(words);
    made.set(out, ops.length);
  }
  let named = outputs.flatMap((t) => views.get(t) ?? [from(t)]);
  if (named.length === 1 && named[0] === ops.length) named = []; // the last tensor needs no name

  const [, h, w, c] = four(input);
  const head = 32 + ops.length * 40 + named.length * 4;
  const file = new Uint8Array(head + 2 * weights.length);
  const view = new DataView(file.buffer);
  file.set(new TextEncoder().encode("LTNET002"));
  [h, w, c, ops.length, weights.length, named.length, ...ops.flat(), ...named].forEach((v, i) => view.setUint32(8 + 4 * i, v, true));
  weights.forEach((v, i) => view.setUint16(head + 2 * i, v, true));
  return file;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [from, to] = process.argv.slice(2);
  if (!to) {
    console.error("usage: node convert.mjs network.tflite network.ltnet");
    process.exit(2);
  }
  const file = convert(new Uint8Array(readFileSync(from)));
  writeFileSync(to, file);
  console.log(`${to}: ${file.length} bytes`);
}
