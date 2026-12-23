// Proves the module and the converter under node: two miniature networks,
// written here as .tflite files with every operator the converter reads, are
// converted, run and compared with arithmetic done by hand; damaged files
// and wrong calls end in errors, and the module still works after them.
// With VISION_NETWORKS=<folder of press, person, faces-near, faces-far and
// mesh.ltnet> it also runs the real ones: pinned answers, times, and memory
// that stays the same from frame to frame.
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
    tables(codes.map((c) => () => table([{ i8: c }, c === 32 ? bytes([...new TextEncoder().encode("Convolution2DTransposeBias")]) : undefined, undefined, { i32: c }]))),
    tables([() => table([
      tables(tensors.map((t, i) => () => table([ints(t.shape), { i8: t.type }, { i32: i }]))),
      ints(inputs), ints(outputs),
      tables(ops.map((o) => () => table([{ i32: codes.indexOf(o.code) }, ints(o.in), ints(o.out), undefined, o.options && { ref: () => table(o.options) }, o.custom && bytes(o.custom)]))),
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
let T = [];
const tensor = (shape, type = 0, data) => T.push({ shape, type, data }) - 1;
let O = [];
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

// The person network's shape: 256 x 144 x 3 in, one channel out, through the
// operators the first one does not have.
T = [];
O = [];
const frameIn = tensor([1, 144, 256, 3]);
const conv = (from, w, outs, values, bias, [h, wide]) => step(3, [from, weight([outs, 1, 1, w], values), weight([outs], bias)], [1, h, wide, outs], [{ i8: 1 }, { i32: 1 }, { i32: 1 }, { i8: 0 }]);
const redLess = conv(frameIn, 3, 1, [2, 0, 0], [-1], [144, 256]); // 2 red - 1
const swish = step(117, [redLess], [1, 144, 256, 1]);
const pooled = step(17, [swish], [1, 72, 128, 1], [{ i8: 0 }, { i32: 2 }, { i32: 2 }, { i32: 2 }, { i32: 2 }]);
const slopes = weight([1, 1, 1], [0.5]);
const bent = step(54, [pooled, slopes], [1, 72, 128, 1]);
const padded = step(34, [bent, tensor([4, 2], 2, i32([0, 0, 0, 0, 0, 0, 0, 1]))], [1, 72, 128, 2]);
const relued = step(19, [conv(padded, 2, 2, [1, 1, -1, 2], [1, 0], [72, 128])], [1, 72, 128, 2]);
const doubled = step(32, [relued, weight([1, 2, 2, 2], [1, 0, 2, 1, 0, 0, -1, 0]), weight([1], [0.5])], [1, 144, 256, 1]);
O.at(-1).custom = i32([2, 2, 2, 1, 1, 0, 0]);
const frameOut = step(14, [doubled], [1, 144, 256, 1]);
const second = tflite({ tensors: T, ops: O, inputs: [frameIn], outputs: [frameOut], codes: [3, 6, 14, 17, 19, 32, 34, 54, 117] });
const net2 = convert(second);
vision.loadPerson(net2);
const people = vision.person(picture, new Uint8Array(256 * 144));
const value = (red, tap) => {
  const x = 2 * red - 1;
  const h = (x * Math.min(6, Math.max(0, x + 3))) / 6;
  const p = h > 0 ? h : h / 2;
  const [a, b] = [Math.max(0, p + 1), Math.max(0, -p)];
  return logistic(0.5 + [a, 2 * a + b, 0, -a][tap]);
};
check(people.width === 256 && people.height === 144 && people.mask.length === 256 * 144, "the person mask's size");
for (const [x, red] of [[20, 1], [200, 0]]) {
  for (let tap = 0; tap < 4; tap++) {
    const got = people.mask[(60 + (tap >> 1)) * 256 + x + (tap & 1)];
    check(Math.abs(got - value(red, tap)) <= 1, `person, red ${red}, tap ${tap}: ${got} for ${value(red, tap)}`);
  }
}
check(Buffer.compare(Buffer.from(vision.person(null).mask), Buffer.from(people.mask)) === 0, "the same pixels again");
throws(() => vision.loadPerson(net), "a press network as a person's");
throws(() => vision.person(picture), "a person after that");
throws(() => vision.loadMesh(net2), "a person network as a mesh");
throws(() => vision.loadFaces({ far: net2 }), "a person network for faces");
throws(() => vision.faces(picture), "faces without a network");
throws(() => vision.mesh(picture, { x: 1, y: 1, side: 9, turn: 0 }), "a mesh without a network");
throws(() => convert(tflite({ tensors: T, ops: O.map((o) => (o.code === 34 ? { ...o, in: [o.in[0], tensor([4, 2], 2, i32([0, 0, 0, 1, 0, 0, 0, 1]))] } : o)), inputs: [frameIn], outputs: [frameOut], codes: [3, 6, 14, 17, 19, 32, 34, 54, 117] })), "padding of another kind");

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

const folder = process.env.VISION_NETWORKS;
if (folder) {
  const file = (name) => new Uint8Array(readFileSync(`${folder}/${name}.ltnet`));
  vision.loadPress(file("press"));
  vision.loadPerson(file("person"));
  vision.loadFaces({ near: file("faces-near"), far: file("faces-far") });
  vision.loadMesh(file("mesh"));
  // A head and shoulders drawn with a few ovals: enough for all of them.
  const [W, H] = [640, 360];
  const drawn = { width: W, height: H, data: new Uint8ClampedArray(W * H * 4) };
  const oval = (cx, cy, rx, ry, colour) => {
    for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) if (((x - cx) / rx) ** 2 + ((y - cy) / ry) ** 2 < 1) drawn.data.set([...colour, 255], (y * W + x) * 4);
  };
  for (let i = 0; i < W * H; i++) drawn.data.set([150, 175 + ((i / W) >> 3), 190, 255], i * 4);
  oval(320, 400, 150, 130, [60, 70, 120]);
  oval(320, 170, 74, 98, [60, 40, 30]);
  oval(320, 180, 62, 82, [205, 160, 130]);
  for (const x of [294, 346]) { oval(x, 165, 11, 6, [245, 245, 245]); oval(x, 165, 5, 6, [50, 30, 20]); oval(x, 148, 15, 3, [70, 45, 35]); }
  oval(320, 192, 8, 12, [185, 135, 110]);
  oval(320, 222, 22, 7, [170, 70, 70]);
  const run = (n, f) => { const t = Array.from({ length: n }, () => { const at = performance.now(); f(); return performance.now() - at; }).sort((a, b) => a - b); return `${t[n >> 1].toFixed(1)} ms (best ${t[0].toFixed(1)})`; };
  const near = (got, want, by, what) => check(Math.abs(got - want) <= by, `${what}: ${got} for ${want}`);
  vision.picture(drawn);
  const thing = vision.press(0.5, 0.5).mask;
  const sum = (m) => m.reduce((a, b) => a + b, 0) / m.length;
  const body = vision.person(drawn).mask;
  const [found, ...others] = vision.faces(drawn);
  const m = vision.mesh(drawn, found.square);
  const seen = { press: sum(thing), person: sum(body), faces: others.length + 1, score: found.score, x: found.x, width: found.width, sure: m.score, nose: [m.points[3], m.points[4]], chin: m.points[152 * 3 + 1], next: m.next.side };
  // Pinned with 0.2.0. Rounding is the same in every engine, so these hold closely.
  for (const [k, want, by] of [["press", 25.4998, 0.05], ["person", 46.4768, 0.05], ["faces", 1, 0], ["score", 0.94499, 1e-3], ["x", 250.463, 0.05], ["width", 134.658, 0.05], ["sure", 1, 1e-3], ["chin", 263.314, 0.05], ["next", 209.554, 0.05]]) near(seen[k], want, by, k);
  near(seen.nose[0], 322.283, 0.05, "nose across");
  near(seen.nose[1], 191.637, 0.05, "nose down");
  console.log(`press ${run(5, () => vision.press(0.5, 0.5))}; person ${run(40, () => vision.person(drawn))}; faces ${run(40, () => vision.faces(drawn))}; mesh ${run(40, () => vision.mesh(drawn, found.square))}`);
  const held = vision.bytes;
  const into = new Float32Array(478 * 3);
  for (let i = 0; i < 100; i++) { vision.person(drawn, body); vision.faces(null); vision.mesh(null, m.next, into); }
  check(vision.bytes === held, `memory grew from ${held} to ${vision.bytes}`);
  console.log(`${(held / 1e6).toFixed(0)} MB held for all five`);
}
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("vision smoke test passed");
