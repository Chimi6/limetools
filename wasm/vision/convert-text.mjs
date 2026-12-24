#!/usr/bin/env node
// Turns the two networks of PP-OCRv6 tiny (ONNX, float32) into the vision
// module's format (crates/vision/src/format.rs), weights as fp16. Same file
// in, same bytes out.
//
//   node convert-text.mjs find det/inference.onnx text-find.ltnet
//   node convert-text.mjs read rec/inference.onnx text-read.ltnet
//   import { convertText } from "./convert-text.mjs"; const bytes = convertText("read", onnx);
//
// The reader knows 6,904 characters, nearly all of them Chinese. Only the
// outputs for the Latin letters, digits and signs in LETTERS are kept, which
// halves the file; the softmax at its end is left to the module.
//
// Batch norms, biases added on their own and activations become part of the
// convolution before them, a matrix product on each column a 1 x 1
// convolution. Field numbers: onnx/onnx.proto. It reads what these networks
// use, and stops with a message at anything else.
import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

/** The reader's letters, in its own order; crates/vision/src/text.rs has the same. */
export const LETTERS = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz¢£¤¥¦§¨©ª«¬®¯°±²³´µ¶·¸¹º»¼½¾¿ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏÐÑÒÓÔÕÖ×ØÙÚÛÜÝÞßàáâãäåæçèéêëìíîïðñòóôõö÷øùúûüýþÿĀāĂăĄąĆćĈĉĊċČčĎďĐđĒēĔĕĖėĘęĚěĜĝĞğĠġĢģĤĥĦħĨĩĪīĬĭĮįİıĲĳĴĵĶķĸĹĺĻļĽľĿŀŁłŃńŅņŇňŉŊŋŌōŎŏŐőŒœŔŕŖŗŘřŚśŜŝŞşŠšŢţŤťŦŧŨũŪūŬŭŮůŰűŲųŴŵŶŷŸŹźŻżŽžſƒẠồ–—―‖‘’“”†‡•‥…‰′″₠₡₤₧₩₪₫€₭₮₱₹₺₽₿℃℉ℎℏℑ℘ℜ™−≠≤≥";
/** Their places in the network's character list, first and last of each run. */
const PLACES = [[0,315],[366,383],[415,437],[496,496],[521,521],[523,524]];
const CHARACTERS = 6904;

const SIZE = { find: [960, 960], read: [48, 320] };

function fail(what) {
  throw new Error(`cannot convert: ${what}`);
}

/** The fields of a protobuf message: [number, value], a value being a number or bytes. */
function* fields(b) {
  let at = 0;
  const varint = () => {
    let v = 0n;
    for (let shift = 0n; ; shift += 7n) {
      if (at >= b.length) fail("a file cut short");
      const x = b[at++];
      v |= BigInt(x & 127) << shift;
      if (x < 128) return Number(BigInt.asIntN(64, v));
    }
  };
  const take = (n) => { if (n < 0 || at + n > b.length) fail("a file cut short"); at += n; return b.subarray(at - n, at); };
  while (at < b.length) {
    const key = varint();
    const wire = key & 7;
    if (wire === 0) yield [key >> 3, varint()];
    else if (wire === 2) yield [key >> 3, take(varint())];
    else if (wire === 5) yield [key >> 3, take(4)];
    else if (wire === 1) yield [key >> 3, take(8)];
    else fail("no ONNX file");
  }
}
const all = (b, n) => [...fields(b)].filter(([k]) => k === n).map(([, v]) => v);
const text = (b) => new TextDecoder().decode(b);
const view = (b) => new DataView(b.buffer, b.byteOffset, b.byteLength);
/** A repeated number, packed or one by one. */
const numbers = (b, n) => all(b, n).flatMap((v) => (typeof v === "number" ? [v] : [...fields(Uint8Array.from([...v].flatMap((x, i) => (i === 0 || v[i - 1] < 128 ? [8, x] : [x]))))].map(([, x]) => x)));

function tensor(b) {
  const [type = 0] = all(b, 2);
  const [raw] = all(b, 9);
  const dims = numbers(b, 1);
  let values;
  if (type === 1) {
    if (raw) { const d = view(raw); values = Float32Array.from({ length: raw.length / 4 }, (_, i) => d.getFloat32(4 * i, true)); } else values = Float32Array.from(all(b, 4).flatMap((v) => { const d = view(v); return Array.from({ length: v.length / 4 }, (_, i) => d.getFloat32(4 * i, true)); }));
  } else if (type === 7) {
    if (raw) { const d = view(raw); values = Array.from({ length: raw.length / 8 }, (_, i) => Number(d.getBigInt64(8 * i, true))); } else values = numbers(b, 7);
  } else fail(`weights of type ${type}`);
  if (values.length !== dims.reduce((a, d) => a * d, 1)) fail("weights of another size");
  return { dims, values };
}

function node(b) {
  const at = {};
  for (const a of all(b, 5)) {
    const name = text(all(a, 1)[0]);
    const [f] = all(a, 2);
    const [i] = all(a, 3);
    const [s] = all(a, 4);
    const [t] = all(a, 5);
    at[name] = t ? tensor(t) : s ? text(s) : f ? view(f).getFloat32(0, true) : i !== undefined ? i : numbers(a, 8);
  }
  return { op: text(all(b, 4)[0]), ins: all(b, 1).map(text), outs: all(b, 2).map(text), at };
}

const scratch = new DataView(new ArrayBuffer(4));
/** float32 to fp16 bits, to the nearest, ties to even. */
function half(x) {
  scratch.setFloat32(0, x);
  const bits = scratch.getUint32(0);
  const sign = (bits >>> 16) & 0x8000;
  const exp = ((bits >>> 23) & 255) - 112;
  const m = bits & 0x7fffff;
  if (exp >= 31) fail("a weight too large for fp16");
  if (exp < -10) return sign;
  const [full, drop] = exp > 0 ? [(exp << 23) | m, 13] : [m | 0x800000, 14 - exp];
  let v = full >>> drop;
  const rest = full & ((1 << drop) - 1);
  const tie = 1 << (drop - 1);
  if (rest > tie || (rest === tie && v & 1)) v++;
  if (v >= 0x7c00) fail("a weight too large for fp16");
  return sign | v;
}

export function convertText(kind, onnx) {
  const [inH, inW] = SIZE[kind] ?? fail(`"${kind}" is neither find nor read`);
  const graph = all(onnx, 7)[0] ?? fail("no ONNX file");
  const nodes = all(graph, 1).map(node);
  const known = new Map(all(graph, 5).map((t) => [text(all(t, 8)[0]), tensor(t)]));
  /** Tensors that are another under a new name or shape. */
  const same = new Map();
  const real = (n) => { while (same.has(n)) n = same.get(n); return n; };
  for (const n of nodes) {
    if (n.op === "Constant") known.set(n.outs[0], n.at.value);
    else if (n.op === "Identity") same.set(n.outs[0], n.ins[0]);
  }
  const weight = (n) => known.get(real(n));
  const list = nodes.filter((n) => n.op !== "Constant" && n.op !== "Identity");
  const readers = new Map();
  for (const n of list) for (const i of n.ins) readers.set(real(i), (readers.get(real(i)) ?? 0) + 1);
  const input = text(all(all(graph, 11).find((v) => !known.has(text(all(v, 1)[0]))) ?? fail("no input"), 1)[0]);

  /** Tensor numbers of this format by name. An op holds its weights as float32 until the end. */
  const made = new Map([[input, 0]]);
  const ops = [];
  const from = (n) => made.get(real(n)) ?? fail(`"${n}" is read before it is made`);
  const add = (n, op) => { ops.push({ act: 0, ...op }); made.set(n.outs[0], ops.length); };
  /** The op that made a tensor nobody but `times` readers of one pattern sees. */
  const before = (name, times) => {
    const op = ops[from(name) - 1];
    if (!op || !op.weights || op.act || readers.get(real(name)) !== times) fail("an activation or sum on its own");
    return op;
  };
  const joins = (n, times = 1) => made.set(n.outs[0], from(n.ins[0])) && before(n.ins[0], times);
  const one = (n) => { const w = weight(n); return w?.values.length === 1 ? w.values[0] : NaN; };
  const near = (a, b) => Math.abs(a - b) < 1e-6;
  const is = (v, ...want) => (v ?? []).join() === want.join();
  const slope = (n) => (near(n.at.beta ?? 0.5, 0.5) && near(n.at.alpha ?? 0.2, 1 / 6) ? 5 : near(n.at.alpha ?? 0.2, 0.2) ? 6 : fail("another hard sigmoid"));
  /** Patterns of several nodes: what each part stands for. */
  const gelu = new Map();
  const swish = new Map();
  let ended = false;

  for (const n of list) {
    const [a, b] = n.ins;
    const w = b === undefined ? undefined : weight(b);
    if (ended) fail("something after the end");
    if (n.op === "Conv") {
      const { dims, values } = w ?? fail("a convolution without weights");
      const [out, per, kh, kw] = dims;
      const group = n.at.group ?? 1;
      const deep = group === 1;
      if (!deep && (group !== out || per !== 1)) fail("a grouped convolution");
      if (!is(n.at.dilations ?? [1, 1], 1, 1)) fail("a dilated kernel");
      const k = Math.max(kh, kw);
      const [sy, sx] = n.at.strides ?? [1, 1];
      const stride = sy === sx ? sy : sy === 2 && sx === 1 && !deep ? 3 : fail("another stride");
      const auto = n.at.auto_pad ?? "NOTSET";
      const pads = n.at.pads ?? [0, 0, 0, 0];
      let pad = 0;
      if (auto === "SAME_UPPER") pad = 1;
      else if (auto !== "NOTSET" || !is(pads, kh >> 1, kw >> 1, kh >> 1, kw >> 1)) fail("another padding");
      else if (k > 1) pad = 2;
      let taps = values;
      if (kh !== kw) {
        // One row of taps in the middle of a square of zeros.
        if (kh !== 1 || deep || !(kw & 1)) fail("an uneven kernel");
        taps = new Float32Array(out * k * k);
        for (let o = 0; o < out; o++) taps.set(values.subarray(o * k, (o + 1) * k), (o * k + (k >> 1)) * k);
      }
      const bias = n.ins[2] ? weight(n.ins[2]).values.slice() : new Float32Array(out);
      add(n, { words: [deep ? 1 : 2, from(a), 0, deep ? out : 0, k, stride, pad], out, weights: taps.slice(), bias });
    } else if (n.op === "MatMul") {
      const [cin, out] = w?.dims ?? fail("a product of two pictures");
      const flipped = new Float32Array(cin * out);
      for (let i = 0; i < cin; i++) for (let o = 0; o < out; o++) flipped[o * cin + i] = w.values[i * out + o];
      add(n, { words: [1, from(a), 0, out, 1, 1, 0], out, weights: flipped, bias: new Float32Array(out) });
    } else if (n.op === "ConvTranspose") {
      const [cin, out, kh, kw] = w.dims;
      if (kh !== 2 || kw !== 2 || !is(n.at.strides, 2, 2) || !is(n.at.pads ?? [0, 0, 0, 0], 0, 0, 0, 0) || (n.at.group ?? 1) !== 1 || n.ins[2]) fail("another transposed convolution");
      const flipped = new Float32Array(4 * cin * out);
      for (let i = 0; i < cin; i++) for (let o = 0; o < out; o++) for (let t = 0; t < 4; t++) flipped[(o * cin + i) * 4 + t] = w.values[(i * out + o) * 4 + t];
      add(n, { words: [12, from(a), 0, out, 0, 0, 0], out, weights: flipped, bias: new Float32Array(out) });
    } else if (n.op === "BatchNormalization") {
      const op = joins(n);
      const [scale, shift, mean, variance] = n.ins.slice(1).map((i) => weight(i).values);
      const per = op.weights.length / op.out;
      for (let o = 0; o < op.out; o++) {
        const by = scale[o] / Math.sqrt(variance[o] + (n.at.epsilon ?? 1e-5));
        for (let t = 0; t < per; t++) op.weights[o * per + t] *= by;
        op.bias[o] = (op.bias[o] - mean[o]) * by + shift[o];
      }
    } else if (n.op === "Relu") {
      joins(n).act = 1;
    } else if (n.op === "HardSigmoid") {
      // Alone, or the first half of a hard swish.
      const twin = list.find((m) => m.op === "Mul" && m.ins.map(real).includes(n.outs[0]) && m.ins.map(real).includes(real(a)));
      if (twin && slope(n) === 5) { swish.set(n.outs[0], real(a)); continue; }
      joins(n).act = slope(n);
    } else if (n.op === "Div" && near(one(b), Math.SQRT2)) {
      gelu.set(n.outs[0], [1, real(a)]);
    } else if (n.op === "Erf" && gelu.get(real(a))?.[0] === 1) {
      gelu.set(n.outs[0], [2, gelu.get(real(a))[1]]);
    } else if (n.op === "Add" && gelu.get(real(a))?.[0] === 2 && one(b) === 1) {
      gelu.set(n.outs[0], [3, gelu.get(real(a))[1]]);
    } else if (n.op === "Mul" && gelu.get(real(b))?.[0] === 3 && gelu.get(real(b))[1] === real(a)) {
      gelu.set(n.outs[0], [4, real(a)]);
    } else if (n.op === "Mul" && gelu.get(real(a))?.[0] === 4 && one(b) === 0.5) {
      const x = gelu.get(real(a))[1];
      before(x, 2).act = 4;
      made.set(n.outs[0], from(x));
    } else if (n.op === "Mul" && swish.get(real(a)) === real(b)) {
      before(b, 2).act = 3;
      made.set(n.outs[0], from(b));
    } else if (n.op === "Add" && w) {
      const op = joins(n);
      if (w.values.length !== op.out) fail("a sum with something else");
      for (let o = 0; o < op.out; o++) op.bias[o] += w.values[o];
    } else if (n.op === "Add" || n.op === "Mul") {
      add(n, { words: [n.op === "Add" ? 3 : 4, from(a), from(b)] });
    } else if (n.op === "GlobalAveragePool" || (n.op === "ReduceMean" && is(n.at.axes, 2, 3) && n.at.keepdims !== 0)) {
      add(n, { words: [5, from(a)] });
    } else if (n.op === "Concat" && n.at.axis === 1) {
      let left = from(a);
      for (const m of n.ins.slice(1)) { ops.push({ act: 0, words: [8, left, from(m)] }); left = ops.length; }
      made.set(n.outs[0], left);
    } else if (n.op === "Resize" && n.at.mode === "nearest" && n.at.coordinate_transformation_mode === "asymmetric" && n.at.nearest_mode === "floor") {
      const [x, y, by, across] = weight(n.ins[2]).values;
      if (x !== 1 || y !== 1 || by !== across || !Number.isInteger(by)) fail("another resizing");
      add(n, { words: [13, from(a), 0, by] });
    } else if (n.op === "AveragePool" && is(n.at.kernel_shape, ...n.at.strides) && is(n.at.pads ?? [0, 0, 0, 0], 0, 0, 0, 0) && !n.at.ceil_mode) {
      add(n, { words: [14, from(a), 0, ...n.at.kernel_shape] });
    } else if (n.op === "MaxPool" && is(n.at.kernel_shape, 2, 2) && is(n.at.strides ?? [1, 1], 1, 1) && n.at.auto_pad === "SAME_UPPER" && !n.at.ceil_mode) {
      add(n, { words: [15, from(a)] });
    } else if (n.op === "Squeeze" || n.op === "Unsqueeze" || n.op === "Transpose") {
      // Pictures one pixel high, held as lists of columns for a while.
      if (kind !== "read") fail(n.op);
      made.set(n.outs[0], from(a));
    } else if (n.op === "Sigmoid") {
      add(n, { words: [6, from(a)] });
      ended = true;
    } else if (n.op === "Softmax") {
      made.set(n.outs[0], from(a));
      ended = true;
    } else fail(`operator ${n.op}`);
  }
  if (!ended) fail("no end");

  if (kind === "read") {
    // "Nothing here" first, the letters, and the space last.
    const last = ops.at(-1);
    if (last.words[0] !== 1 || last.out !== CHARACTERS + 2) fail("a reader of other characters");
    const keep = [0, ...PLACES.flatMap(([lo, hi]) => Array.from({ length: hi - lo + 1 }, (_, i) => lo + i + 1)), CHARACTERS + 1];
    if (keep.length !== [...LETTERS].length + 2) fail("letters and places that differ");
    const per = last.weights.length / last.out;
    last.weights = Float32Array.from(keep.flatMap((o) => [...last.weights.subarray(o * per, (o + 1) * per)]));
    last.bias = Float32Array.from(keep, (o) => last.bias[o]);
    last.out = last.words[3] = keep.length;
  }

  const weights = [];
  const push = (values) => { const at = weights.length; for (const v of values) weights.push(half(v)); return at; };
  const words = ops.flatMap((op) => {
    const row = new Array(10).fill(0);
    op.words.forEach((v, i) => { row[i] = v; });
    row[7] = op.act;
    if (op.weights) { row[8] = push(op.weights); row[9] = push(op.bias); }
    return row;
  });
  const head = 32 + words.length * 4;
  const file = new Uint8Array(head + 2 * weights.length);
  const out = new DataView(file.buffer);
  file.set(new TextEncoder().encode("LTNET002"));
  [inH, inW, 3, ops.length, weights.length, 0, ...words].forEach((v, i) => out.setUint32(8 + 4 * i, v, true));
  weights.forEach((v, i) => out.setUint16(head + 2 * i, v, true));
  return file;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [kind, from, to] = process.argv.slice(2);
  if (!to) {
    console.error("usage: node convert-text.mjs find|read network.onnx network.ltnet");
    process.exit(2);
  }
  const file = convertText(kind, new Uint8Array(readFileSync(from)));
  writeFileSync(to, file);
  console.log(`${to}: ${file.length} bytes`);
}
