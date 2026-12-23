// Proves the module and the converter under node: a miniature network,
// written here as a .tflite file with every operator the converter reads, is
// converted, run and compared with arithmetic done by hand; damaged files
// and wrong calls end in errors, and the module still works after them.
// With VISION_PRESS=<press.ltnet> it also times the real network.
import { readFileSync } from "node:fs";
import { convert } from "./convert.mjs";
import { Vision } from "./vision.js";

const wasm = readFileSync(process.argv[2] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_vision_wasm.wasm", import.meta.url));
const vision = await Vision.load(wasm);
const failures = [];
const check = (ok, what) => { if (!ok) failures.push(what); };
const throws = (f, what) => { try { f(); failures.push(`${what}: no error`); } catch (e) { check(e instanceof Error && !(e instanceof WebAssembly.RuntimeError), `${what}: ${e}`); } };

/** A FlatBuffers writer just large enough: tables, vectors and scalars, front to back. */
function tflite({ tensors, ops, inputs, outputs, codes }) {
  const b = [];
  const u8 = (v) => b.push(v & 255);
  const u16 = (v) => { u8(v); u8(v >> 8); };
  const u32 = (v) => { u16(v); u16(v >>> 16); };
  const patch = (at, to) => { const d = to - at; for (let i = 0; i < 4; i++) b[at + i] = (d >>> (8 * i)) & 255; };
  const align = () => { while (b.length % 4) u8(0); };
  // fields: undefined | {i32} | {i8} | {ref: () => offset}
  const table = (fields) => {
    align();
    const sizes = fields.map((f) => (f === undefined ? 0 : 4));
    const vt = b.length;
    u16(4 + 2 * fields.length);
    u16(4 + sizes.reduce((a, c) => a + c, 0));
    let o = 4;
    for (const s of sizes) { u16(s ? o : 0); o += s; }
    align();
    const t = b.length;
    u32(t - vt);
    const later = [];
    for (const f of fields) {
      if (f === undefined) continue;
      if (f.ref) later.push([b.length, f.ref]);
      u32(f.i32 ?? f.i8 ?? 0);
    }
    for (const [at, make] of later) patch(at, make());
    return t;
  };
  const ints = (v) => ({ ref: () => { align(); const at = b.length; u32(v.length); v.forEach(u32); return at; } });
  const bytes = (v) => ({ ref: () => { align(); const at = b.length; u32(v.length); v.forEach(u8); return at; } });
  const tables = (makers) => ({ ref: () => { align(); const at = b.length; u32(makers.length); const slots = makers.map(() => { u32(0); return b.length - 4; }); makers.forEach((m, i) => patch(slots[i], m())); return at; } });
  u32(0);
  const root = table([
    { i32: 3 },
    tables(codes.map((c) => () => table([{ i8: c }, undefined, undefined, { i32: c }]))),
    tables([() => table([
      tables(tensors.map((t, i) => () => table([ints(t.shape), { i8: t.type }, { i32: i }]))),
      ints(inputs), ints(outputs),
      tables(ops.map((o) => () => table([{ i32: codes.indexOf(o.code) }, ints(o.in), ints(o.out), undefined, o.options && { ref: () => table(o.options) }]))),
    ])]),
    undefined,
    tables(tensors.map((t) => () => table([t.data ? bytes(t.data) : undefined]))),
  ]);
  patch(0, root);
  return Uint8Array.from(b);
}
const f16 = (values) => values.flatMap((v) => { const h = { 0: 0, 1: 0x3c00, 2: 0x4000, "-1": 0xbc00, 0.5: 0x3800 }[v]; return [h & 255, h >> 8]; });
const i32 = (values) => [...new Uint8Array(Int32Array.from(values).buffer)];

// The press network's shape: 512 x 512 x 4 in, one channel out. It takes the
// red channel less the green one where the disc is not, through every op.
const S = 512;
const T = [];
const tensor = (shape, type = 0, data) => T.push({ shape, type, data }) - 1;
const O = [];
const CODES = [0, 2, 3, 4, 6, 14, 18, 23, 40];
const weight = (shape, values) => { const half = tensor(shape, 1, f16(values)); const id = tensor(shape); O.push({ code: 6, in: [half], out: [id] }); return id; };
const step = (code, ins, shape, options) => { const out = tensor(shape); O.push({ code, in: ins, out: [out], options }); return out; };
const input = tensor([1, S, S, 4]);
// red - green, and the disc
const mix = step(3, [input, weight([2, 1, 1, 4], [1, -1, 0, 0, 0, 0, 0, 1]), weight([2], [0, 0])], [1, S, S, 2], [{ i8: 0 }, { i32: 1 }, { i32: 1 }, { i8: 0 }]);
// 3 x 3 depthwise, stride 2, "same": the middle tap of each window
const deep = step(4, [mix, weight([1, 3, 3, 2], [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0]), weight([2], [0, 0])], [1, S / 2, S / 2, 2], [{ i8: 0 }, { i32: 2 }, { i32: 2 }, { i32: 1 }, { i8: 3 }]);
const sum = step(0, [deep, deep], [1, S / 2, S / 2, 2], [{ i8: 0 }]);
const back = step(23, [sum, tensor([2], 2, i32([S, S]))], [1, S, S, 2], [undefined, undefined, { i8: 0 }, { i8: 1 }]);
const mean = step(40, [back, tensor([2], 2, i32([1, 2]))], [1, 1, 1, 2], [{ i8: 1 }]);
const product = step(18, [back, mean], [1, S, S, 2], [{ i8: 0 }]);
const both = step(2, [back, product], [1, S, S, 4], [{ i32: 3 }]);
const last = step(3, [both, weight([1, 1, 1, 4], [1, 2, 0, 0]), weight([1], [-1])], [1, S, S, 1], [{ i8: 1 }, { i32: 1 }, { i32: 1 }, { i8: 0 }]);
const output = step(14, [last], [1, S, S, 1]);
const source = tflite({ tensors: T, ops: O, inputs: [input], outputs: [output], codes: CODES });
const net = convert(source);
check(Buffer.compare(Buffer.from(net), Buffer.from(convert(source))) === 0, "the converter repeats itself");

vision.loadPress(net);
const [w, h] = [640, 300];
const picture = { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
for (let i = 0; i < w * h; i++) picture.data.set(i % w < w / 2 ? [255, 51, 0, 255] : [0, 255, 0, 255], i * 4);
vision.picture(picture);
const { mask, side } = vision.press(0.75, 0.25);
const logistic = (v) => Math.floor(255 / (1 + Math.exp(-v)) + 0.5);
const at = (x, y) => mask[Math.floor(y * S) * S + Math.floor(x * S)];
check(side === S && mask.length === S * S, "the mask's size");
check(Math.abs(at(0.1, 0.5) - logistic(2 * 0.8 - 1)) <= 1, `left: ${at(0.1, 0.5)}`);
check(Math.abs(at(0.9, 0.9) - logistic(-1)) <= 1, `right: ${at(0.9, 0.9)}`);
check(Math.abs(at(0.75, 0.25) - logistic(2 * 2 - 1)) <= 1, `the disc: ${at(0.75, 0.25)}`);

throws(() => vision.press(1.5, 0), "a press outside the picture");
throws(() => vision.press(NaN, 0), "a press nowhere");
throws(() => vision.picture({ width: 3, height: 3, data: new Uint8ClampedArray(5) }), "pixels of another size");
for (const [what, damage] of [["cut short", (f) => f.slice(0, -2)], ["empty", () => new Uint8Array()], ["another file", () => source], ["a huge size", (f) => { f[11] = 255; return f; }], ["a tensor not made", (f) => { f[37] = 200; return f; }]]) {
  throws(() => vision.loadPress(damage(net.slice())), what);
  throws(() => vision.press(0.5, 0.5), `${what}, then a press`);
}
throws(() => convert(source.slice(0, 200)), "a cut .tflite");
throws(() => convert(new Uint8Array(64)), "no .tflite");
vision.loadPress(net);
vision.picture(picture);
check(Buffer.compare(Buffer.from(vision.press(0.75, 0.25).mask), Buffer.from(mask)) === 0, "the same mask after errors");
const version = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];
check(vision.version === version, `version ${vision.version}`);

if (process.env.VISION_PRESS) {
  vision.loadPress(readFileSync(process.env.VISION_PRESS));
  vision.picture(picture);
  const times = Array.from({ length: 7 }, () => { const t = performance.now(); vision.press(0.5, 0.5); return performance.now() - t; }).sort((a, b) => a - b);
  console.log(`press: ${times[3].toFixed(0)} ms (median of 7, best ${times[0].toFixed(0)}), ${(vision.bytes / 1e6).toFixed(0)} MB held`);
}
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("vision smoke test passed");
