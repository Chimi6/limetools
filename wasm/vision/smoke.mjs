// Proves the module and the converter under node: two miniature networks,
// written here as .tflite files with every operator the converter reads, are
// converted, run and compared with arithmetic done by hand; damaged files
// and wrong calls end in errors, and the module still works after them.
// With VISION_NETWORKS=<folder of press, person, faces-near, faces-far,
// mesh, text-find and text-read.ltnet> it also runs the real ones: pinned answers, times, and memory
// that stays the same from frame to frame.
import { readFileSync } from "node:fs";
import { convert } from "./convert.mjs";
import { LETTERS, convertText } from "./convert-text.mjs";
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

// Text: two miniature ONNX files. The finder calls dark places text; the
// reader calls a column "A" where it is dark, and nothing where it is light,
// through the patterns the converter joins.
{
  const v = (n) => { const b = []; let x = BigInt.asUintN(64, BigInt(n)); do { b.push(Number(x & 127n) | (x > 127n ? 128 : 0)); x >>= 7n; } while (x); return b; };
  const part = (field, body) => [...v((field << 3) | 2), ...v(body.length), ...body];
  const num = (field, n) => [...v(field << 3), ...v(n)];
  const str = (t) => [...new TextEncoder().encode(t)];
  const floats = (a) => [...new Uint8Array(Float32Array.from(a).buffer)];
  const weightOf = (name, dims, a) => part(5, [...dims.flatMap((d) => num(1, d)), ...num(2, 1), ...part(8, str(name)), ...part(9, floats(a))]);
  const attr = (name, value) => part(5, [...part(1, str(name)), ...(typeof value === "number" && Number.isInteger(value) ? num(3, value) : typeof value === "number" ? [...v((2 << 3) | 5), ...floats([value])] : value.flatMap((x) => num(8, x)))]);
  const node = (op, ins, out, attrs = {}) => part(1, [...ins.flatMap((i) => part(1, str(i))), ...part(2, str(out)), ...part(4, str(op)), ...Object.entries(attrs).flatMap(([k, a]) => attr(k, a))]);
  const onnx = (parts) => Uint8Array.from(part(7, [...parts.flat(), ...part(11, part(1, str("x")))]));
  // The finder sees (p - mean) / deviation, about -2 for ink and 2 for paper.
  const finder = (end = "Sigmoid") => onnx([weightOf("w", [1, 3, 3, 3], Array.from({ length: 27 }, (_, i) => (i % 9 === 4 ? -4 : 0))), weightOf("b", [1, 1, 1, 1], [-3]), node("Conv", ["x", "w"], "a", { pads: [1, 1, 1, 1], strides: [1, 1] }), node("Add", ["a", "b"], "c"), node(end, ["c"], "y")]);
  // 0.35 comes out of the GELU for paper, 1.4 for ink, and about 0.8 for a
  // column of a bar with paper above and below it.
  const N = 6906;
  const last = new Float32Array(2 * N);
  const lastBias = new Float32Array(N).fill(-60);
  lastBias[0] = 4; // nothing
  const A = [...LETTERS].indexOf("A") + 1; // the first 316 places are the letters'
  last[A] = 40;
  lastBias[A] = -20;
  const reader = () => onnx([
    weightOf("w", [2, 3, 1, 1], [-0.5, 0, 0, 0, -0.5, 0]), weightOf("one", [2], [2, 2]), weightOf("nil", [2], [0.5, 0.5]), weightOf("m", [2], [-0.5, -0.5]), weightOf("v", [2], [4, 4]),
    weightOf("root", [1], [Math.SQRT2]), weightOf("unit", [1], [1]), weightOf("half", [1], [0.5]), weightOf("l", [2, N], last), weightOf("lb", [N], lastBias),
    node("Conv", ["x", "w"], "a", { strides: [1, 1] }), node("BatchNormalization", ["a", "one", "nil", "m", "v"], "a2", { epsilon: 1e-9 }), node("Identity", ["a2"], "a3"),
    node("Div", ["a3", "root"], "g1"), node("Erf", ["g1"], "g2"), node("Add", ["g2", "unit"], "g3"), node("Mul", ["a3", "g3"], "g4"), node("Mul", ["g4", "half"], "g"),
    node("AveragePool", ["g"], "p1", { kernel_shape: [8, 2], strides: [8, 2] }), node("AveragePool", ["p1"], "p2", { kernel_shape: [6, 4], strides: [6, 4] }),
    node("Squeeze", ["p2"], "s1"), node("Transpose", ["s1"], "s2"), node("MatMul", ["s2", "l"], "m1"), node("Add", ["m1", "lb"], "m2"), node("Softmax", ["m2"], "y"),
  ]);
  check(vision.letters === LETTERS, "the converter's letters are not the module's");
  const [find, read] = [convertText("find", finder()), convertText("read", reader())];
  vision.loadText({ find, read });
  // A line of two bars, and one more below.
  const [w, h] = [640, 640];
  const page = { width: w, height: h, data: new Uint8ClampedArray(w * h * 4).fill(255) };
  const bar = (x, y, bw, bh, c) => { for (let j = y; j < y + bh; j++) for (let i = x; i < x + bw; i++) page.data.set([c, c, c], (j * w + i) * 4); };
  bar(64, 96, 200, 30, 0);
  bar(400, 96, 160, 30, 0);
  bar(64, 300, 200, 30, 0);
  check(vision.text(page) === 3, "three pieces");
  let read3 = 0;
  while (vision.textStep()) read3++;
  const { sure, sideways, lines } = vision.textLines();
  const [first] = lines[0]?.words ?? [];
  check(read3 === 3 && lines.length === 2 && lines[0].words.length === 2 && lines[1].words.length === 1 && lines[1].apart && !sideways, `lines ${JSON.stringify(lines)}`);
  check(first && first.text === "A" && Math.abs(first.x - 164) < 3 && Math.abs(first.y - 111) < 2 && Math.abs(first.width - 200) < 8 && first.turn === 0, `the first word ${JSON.stringify(first)}`);
  check(sure > 0 && sure <= 1, `sure ${sure}`);
  check(vision.text({ ...page, data: new Uint8ClampedArray(w * h * 4).fill(255) }) === 0 && !vision.textStep() && vision.textLines().lines.length === 0, "an empty page");
  throws(() => vision.loadText({ find: read, read: find }), "the two the wrong way round");
  throws(() => vision.text(page), "text without a network");
  throws(() => convertText("find", finder("Tanh")), "an operator it does not know");
  throws(() => convertText("read", finder()), "a finder as a reader");
  throws(() => convertText("find", finder().slice(0, 60)), "a cut .onnx");
  vision.loadText({ find, read });
}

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
  // Capital letters that are made of bars, twice on a page.
  vision.loadText({ find: file("text-find"), read: file("text-read") });
  const sheet = { width: 1200, height: 800, data: new Uint8ClampedArray(1200 * 800 * 4).fill(255) };
  const BARS = { H: [[0, 0, 5, 40], [21, 0, 5, 40], [0, 17, 26, 5]], E: [[0, 0, 5, 40], [0, 0, 24, 5], [0, 17, 21, 5], [0, 35, 24, 5]], L: [[0, 0, 5, 40], [0, 35, 22, 5]], T: [[0, 0, 28, 5], [11, 0, 5, 40]], F: [[0, 0, 5, 40], [0, 0, 24, 5], [0, 17, 20, 5]], I: [[0, 0, 5, 40]] };
  const print = (words, x0, y0) => { let at = x0; for (const c of words) { for (const [x, y, w, h] of BARS[c] ?? []) for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) sheet.data.set([20, 20, 20], ((y0 + y + j) * 1200 + at + x + i) * 4); at += c === " " ? 20 : c === "I" ? 13 : 34; } };
  print("THE TITLE", 200, 150);
  print("LEFT HILL FIFTH", 200, 240);
  const readAll = () => { vision.text(sheet); while (vision.textStep()); return vision.textLines(); };
  const page = readAll();
  check(page.lines.map((l) => l.words.map((w) => w.text).join(" ")).join("|") === "THE TITLE|LEFT HILL FIFTH", `printed letters: ${JSON.stringify(page)}`);
  near(page.lines[1]?.words[1]?.x ?? 0, 409, 4, "the middle of HILL");
  near(page.sure, 0.98, 0.03, "sure of printed letters");
  console.log(`a page with two lines ${run(5, readAll)}`);
  vision.picture(drawn);
  const held = vision.bytes;
  const into = new Float32Array(478 * 3);
  for (let i = 0; i < 100; i++) { vision.person(drawn, body); vision.faces(null); vision.mesh(null, m.next, into); }
  check(vision.bytes === held, `memory grew from ${held} to ${vision.bytes}`);
  console.log(`${(held / 1e6).toFixed(0)} MB held for all of them`);
}
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("vision smoke test passed");
