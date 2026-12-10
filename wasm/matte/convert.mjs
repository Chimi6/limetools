// limetools matte: the converter from an ONNX file to the module's own
// weights format. Runs under node at build time (no dependencies), or in a
// page. It reads only what the matte runtime can run: 3x3 (and other)
// convolutions with ReLU, 2x2 max-pooling, bilinear resizing, channel
// concatenation, addition and a sigmoid, which is what IS-Net (DIS) and
// models like it are made of. Anything else is refused, naming the node.
//
//   node convert.mjs isnet_fp16.onnx isnet.matte
//
//   import { convertOnnx } from "./convert.mjs";
//   const { bytes, info } = convertOnnx(onnxBytes);
//
// The same input always gives the same bytes. The format is described in
// README.md ("The weights format") and read by crates/matte/src/format.rs.

const MAGIC = [0x4c, 0x54, 0x4d, 0x41, 0x54, 0x54, 0x45, 0x31]; // "LTMATTE1"
export const FORMAT_VERSION = 1;
export const OP = { conv: 1, maxpool: 2, resize: 3, add: 4, sigmoid: 5, concat: 6, relu: 7 };
const OP_WORDS = 16;

// ---- a minimal protobuf reader (the parts of onnx.proto used here) ----

function reader(bytes) {
  let pos = 0;
  const varint = () => {
    let result = 0n;
    let shift = 0n;
    for (;;) {
      const b = bytes[pos++];
      if (b === undefined) throw new Error("truncated protobuf");
      result |= BigInt(b & 0x7f) << shift;
      if (b < 0x80) return result;
      shift += 7n;
    }
  };
  return {
    done: () => pos >= bytes.length,
    /** The next field: { field, wire, value } where value is a BigInt or a Uint8Array. */
    next() {
      const key = Number(varint());
      const field = key >>> 3;
      const wire = key & 7;
      let value;
      if (wire === 0) value = varint();
      else if (wire === 1) { value = bytes.subarray(pos, pos + 8); pos += 8; }
      else if (wire === 2) {
        const len = Number(varint());
        if (pos + len > bytes.length) throw new Error("truncated protobuf");
        value = bytes.subarray(pos, pos + len);
        pos += len;
      } else if (wire === 5) { value = bytes.subarray(pos, pos + 4); pos += 4; }
      else throw new Error(`unsupported protobuf wire type ${wire}`);
      return { field, wire, value };
    },
  };
}

const utf8 = (b) => new TextDecoder().decode(b);

function* fields(bytes) {
  const r = reader(bytes);
  while (!r.done()) yield r.next();
}

/** Packed or repeated varints. */
function int64s(f, into) {
  if (f.wire === 0) into.push(BigInt.asIntN(64, f.value));
  else for (const v of packedVarints(f.value)) into.push(BigInt.asIntN(64, v));
}

function packedVarints(bytes) {
  const out = [];
  let pos = 0;
  while (pos < bytes.length) {
    let result = 0n;
    let shift = 0n;
    for (;;) {
      const b = bytes[pos++];
      result |= BigInt(b & 0x7f) << shift;
      if (b < 0x80) break;
      shift += 7n;
    }
    out.push(result);
  }
  return out;
}

const DT = { FLOAT: 1, INT64: 7, FLOAT16: 10 };

function parseTensor(bytes) {
  const t = { dims: [], dataType: 0, name: "", raw: null, floats: [], int64: [] };
  for (const f of fields(bytes)) {
    if (f.field === 1) int64s(f, t.dims);
    else if (f.field === 2) t.dataType = Number(f.value);
    else if (f.field === 8) t.name = utf8(f.value);
    else if (f.field === 9) t.raw = f.value;
    else if (f.field === 4) {
      if (f.wire === 5) t.floats.push(new DataView(f.value.buffer, f.value.byteOffset, 4).getFloat32(0, true));
      else for (let i = 0; i < f.value.length; i += 4) t.floats.push(new DataView(f.value.buffer, f.value.byteOffset + i, 4).getFloat32(0, true));
    } else if (f.field === 7) int64s(f, t.int64);
    else if (f.field === 5) { /* int32_data: fp16 bits when not raw */
      const list = [];
      int64s(f, list);
      t.int32 = (t.int32 ?? []).concat(list.map(Number));
    }
  }
  t.dims = t.dims.map(Number);
  return t;
}

function tensorInt64s(t) {
  if (t.dataType !== DT.INT64) throw new Error(`tensor ${t.name}: expected int64`);
  if (t.raw) {
    const dv = new DataView(t.raw.buffer, t.raw.byteOffset, t.raw.byteLength);
    const out = [];
    for (let i = 0; i < t.raw.byteLength; i += 8) out.push(Number(dv.getBigInt64(i, true)));
    return out;
  }
  return t.int64.map(Number);
}

/** The tensor's values as fp16 bits (rounding float32 to nearest even). */
function tensorF16(t) {
  const n = t.dims.reduce((a, b) => a * b, 1);
  if (t.dataType === DT.FLOAT16) {
    if (t.raw) {
      if (t.raw.byteLength !== 2 * n) throw new Error(`tensor ${t.name}: size`);
      const out = new Uint16Array(n);
      const dv = new DataView(t.raw.buffer, t.raw.byteOffset, t.raw.byteLength);
      for (let i = 0; i < n; i++) out[i] = dv.getUint16(2 * i, true);
      return out;
    }
    return Uint16Array.from(t.int32 ?? []);
  }
  if (t.dataType === DT.FLOAT) {
    let values = t.floats;
    if (t.raw) {
      const dv = new DataView(t.raw.buffer, t.raw.byteOffset, t.raw.byteLength);
      values = [];
      for (let i = 0; i < n; i++) values.push(dv.getFloat32(4 * i, true));
    }
    return Uint16Array.from(values, f32ToF16);
  }
  throw new Error(`tensor ${t.name}: data type ${t.dataType} is not float`);
}

/** float32 to IEEE half, round to nearest even. */
export function f32ToF16(value) {
  const f = new Float32Array([value]);
  const x = new Uint32Array(f.buffer)[0];
  const sign = (x >>> 16) & 0x8000;
  const exp = (x >>> 23) & 0xff;
  let mant = x & 0x7fffff;
  if (exp === 0xff) return sign | 0x7c00 | (mant ? 0x200 : 0);
  let e = exp - 127 + 15;
  if (e >= 0x1f) return sign | 0x7c00;
  if (e <= 0) {
    if (e < -10) return sign;
    mant |= 0x800000;
    const shift = 14 - e;
    let half = mant >>> shift;
    const rest = mant & ((1 << shift) - 1);
    const mid = 1 << (shift - 1);
    if (rest > mid || (rest === mid && (half & 1))) half++;
    return sign | half;
  }
  let half = (e << 10) | (mant >>> 13);
  const rest = mant & 0x1fff;
  if (rest > 0x1000 || (rest === 0x1000 && (half & 1))) half++;
  return sign | half;
}

function parseAttribute(bytes) {
  const a = { name: "", ints: [], i: null, f: null, s: null, t: null };
  for (const f of fields(bytes)) {
    if (f.field === 1) a.name = utf8(f.value);
    else if (f.field === 3) a.i = Number(BigInt.asIntN(64, f.value));
    else if (f.field === 2) a.f = new DataView(f.value.buffer, f.value.byteOffset, 4).getFloat32(0, true);
    else if (f.field === 4) a.s = utf8(f.value);
    else if (f.field === 5) a.t = parseTensor(f.value);
    else if (f.field === 8) int64s(f, a.ints);
  }
  a.ints = a.ints.map(Number);
  return a;
}

function parseNode(bytes) {
  const n = { inputs: [], outputs: [], name: "", op: "", attrs: {} };
  for (const f of fields(bytes)) {
    if (f.field === 1) n.inputs.push(utf8(f.value));
    else if (f.field === 2) n.outputs.push(utf8(f.value));
    else if (f.field === 3) n.name = utf8(f.value);
    else if (f.field === 4) n.op = utf8(f.value);
    else if (f.field === 5) {
      const a = parseAttribute(f.value);
      n.attrs[a.name] = a;
    }
  }
  return n;
}

function parseValueInfo(bytes) {
  const v = { name: "", dims: [] };
  for (const f of fields(bytes)) {
    if (f.field === 1) v.name = utf8(f.value);
    else if (f.field === 2) {
      for (const tf of fields(f.value)) {
        if (tf.field !== 1) continue; // tensor_type
        for (const tt of fields(tf.value)) {
          if (tt.field !== 2) continue; // shape
          for (const dim of fields(tt.value)) {
            let value = 0;
            for (const df of fields(dim.value)) if (df.field === 1) value = Number(df.value);
            v.dims.push(value);
          }
        }
      }
    }
  }
  return v;
}

function parseModel(bytes) {
  let graphBytes = null;
  for (const f of fields(bytes)) if (f.field === 7) graphBytes = f.value;
  if (!graphBytes) throw new Error("not an ONNX model (no graph)");
  const g = { nodes: [], initializers: new Map(), inputs: [], outputs: [] };
  for (const f of fields(graphBytes)) {
    if (f.field === 1) g.nodes.push(parseNode(f.value));
    else if (f.field === 5) {
      const t = parseTensor(f.value);
      g.initializers.set(t.name, t);
    } else if (f.field === 11) g.inputs.push(parseValueInfo(f.value));
    else if (f.field === 12) g.outputs.push(parseValueInfo(f.value));
  }
  return g;
}

// ---- graph lowering ----

const attr = (node, name, fallback) => {
  const a = node.attrs[name];
  if (!a) return fallback;
  if (a.t) return a.t;
  if (a.ints.length) return a.ints;
  if (a.i !== null) return a.i;
  if (a.s !== null) return a.s;
  if (a.f !== null) return a.f;
  return fallback;
};

/**
 * Converts an ONNX model's bytes. Options: `mean` and `std` (per RGB
 * channel, on 0..255 values) are the input normalisation recorded in the
 * file; the defaults are IS-Net's as IMG.LY runs it, (v - 128) / 256.
 * Returns `{ bytes, info }`.
 */
export function convertOnnx(onnx, options = {}) {
  const mean = options.mean ?? [128, 128, 128];
  const std = options.std ?? [256, 256, 256];
  const g = parseModel(onnx instanceof Uint8Array ? onnx : new Uint8Array(onnx));
  const realInputs = g.inputs.filter((i) => !g.initializers.has(i.name));
  if (realInputs.length !== 1 || g.outputs.length !== 1) throw new Error("expected one input and one output");
  const input = realInputs[0];
  if (input.dims.length !== 4 || input.dims[1] !== 3) throw new Error(`input ${input.name} is not [1,3,H,W]`);
  const trainSize = input.dims[2];

  // Tensors: id, channels and (for shape bookkeeping) the size at trainSize.
  const tensors = [];
  const ids = new Map(); // onnx name -> tensor id
  const newTensor = (name, c, h, w) => {
    const id = tensors.length;
    tensors.push({ c, h, w, name });
    ids.set(name, id);
    return id;
  };
  newTensor(input.name, 3, input.dims[2], input.dims[3]);

  const consts = new Map(); // onnx name -> number[] (shape glue)
  const consumers = new Map();
  for (const n of g.nodes) for (const i of n.inputs) if (i) consumers.set(i, (consumers.get(i) ?? 0) + 1);
  const ops = [];
  const weights = []; // Uint16Array pieces
  let wlen = 0;
  const pushWeights = (arr) => {
    const off = wlen;
    weights.push(arr);
    wlen += arr.length;
    return off;
  };
  const tensorOf = (name, node) => {
    const id = ids.get(name);
    if (id === undefined) throw new Error(`${node.op} ${node.name}: input ${name} is not a tensor the runtime knows`);
    return id;
  };

  for (const n of g.nodes) {
    const fail = (why) => { throw new Error(`${n.op} ${n.name}: ${why}`); };
    switch (n.op) {
      case "Constant": {
        const t = attr(n, "value", null);
        if (!t || t.dataType !== DT.INT64) fail("only int64 constants (shape glue) are supported");
        consts.set(n.outputs[0], tensorInt64s(t));
        break;
      }
      case "Shape": {
        const t = tensors[tensorOf(n.inputs[0], n)];
        consts.set(n.outputs[0], [1, t.c, t.h, t.w]);
        break;
      }
      case "Slice": {
        const data = consts.get(n.inputs[0]);
        const [start] = consts.get(n.inputs[1]) ?? fail("slice start not constant");
        const [end] = consts.get(n.inputs[2]) ?? fail("slice end not constant");
        if (!data) fail("slice of a non-constant");
        consts.set(n.outputs[0], data.slice(start, end));
        break;
      }
      case "Cast": {
        // fp16 <-> fp32 casts: the runtime computes in float32 throughout.
        const to = attr(n, "to", 0);
        if (to !== DT.FLOAT && to !== DT.FLOAT16) fail(`cast to type ${to}`);
        ids.set(n.outputs[0], tensorOf(n.inputs[0], n));
        break;
      }
      case "Concat": {
        const axis = attr(n, "axis", 0);
        if (n.inputs.every((i) => consts.has(i))) {
          consts.set(n.outputs[0], n.inputs.flatMap((i) => consts.get(i)));
          break;
        }
        if (axis !== 1 || n.inputs.length !== 2) fail("only two-input channel concatenation");
        const [a, b] = n.inputs.map((i) => tensorOf(i, n));
        if (tensors[a].h !== tensors[b].h || tensors[a].w !== tensors[b].w) fail("concatenated tensors differ in size");
        const out = newTensor(n.outputs[0], tensors[a].c + tensors[b].c, tensors[a].h, tensors[a].w);
        ops.push([OP.concat, out, a, b]);
        break;
      }
      case "Conv": {
        const x = tensorOf(n.inputs[0], n);
        const w = g.initializers.get(n.inputs[1]) ?? fail("weights are not an initializer");
        const b = n.inputs[2] ? g.initializers.get(n.inputs[2]) ?? fail("bias is not an initializer") : null;
        const [cout, cin, kh, kw] = w.dims;
        if (attr(n, "group", 1) !== 1) fail("grouped convolution");
        if (cin !== tensors[x].c) fail(`expects ${cin} channels, input has ${tensors[x].c}`);
        const [sh, sw] = attr(n, "strides", [1, 1]);
        const [dh, dw] = attr(n, "dilations", [1, 1]);
        const [pt, pl, pb, pr] = attr(n, "pads", [0, 0, 0, 0]);
        if (attr(n, "auto_pad", "NOTSET") !== "NOTSET") fail("auto_pad");
        if (kh !== kw || sh !== sw || dh !== dw || pt !== pl || pt !== pb || pt !== pr) fail("only square kernels, strides, dilations and symmetric pads");
        const wOff = pushWeights(tensorF16(w));
        const bOff = b ? pushWeights(tensorF16(b)) : 0xffffffff;
        const h = Math.floor((tensors[x].h + 2 * pt - dh * (kh - 1) - 1) / sh) + 1;
        const wd = Math.floor((tensors[x].w + 2 * pt - dw * (kw - 1) - 1) / sw) + 1;
        // A ReLU that is the convolution's only consumer is fused into it.
        const relu = g.nodes.find((m) => m.op === "Relu" && m.inputs[0] === n.outputs[0]);
        const fuse = relu && consumers.get(n.outputs[0]) === 1;
        const out = newTensor(fuse ? relu.outputs[0] : n.outputs[0], cout, h, wd);
        if (fuse) relu.fused = true;
        ops.push([OP.conv, out, x, 0, cin, cout, kh, sh, dh, pt, fuse ? 1 : 0, wOff, bOff]);
        break;
      }
      case "Relu": {
        if (n.fused) break;
        const x = tensorOf(n.inputs[0], n);
        const out = newTensor(n.outputs[0], tensors[x].c, tensors[x].h, tensors[x].w);
        ops.push([OP.relu, out, x]);
        break;
      }
      case "MaxPool": {
        const x = tensorOf(n.inputs[0], n);
        const k = attr(n, "kernel_shape", []);
        const s = attr(n, "strides", [1, 1]);
        const pads = attr(n, "pads", [0, 0, 0, 0]);
        if (k.join() !== "2,2" || s.join() !== "2,2" || pads.some((p) => p) || attr(n, "ceil_mode", 0) !== 0) fail("only 2x2 max-pooling with stride 2, no padding, floor mode");
        const t = tensors[x];
        const out = newTensor(n.outputs[0], t.c, Math.floor(t.h / 2), Math.floor(t.w / 2));
        ops.push([OP.maxpool, out, x]);
        break;
      }
      case "Resize": {
        const x = tensorOf(n.inputs[0], n);
        if (attr(n, "mode", "nearest") !== "linear" || attr(n, "coordinate_transformation_mode", "half_pixel") !== "half_pixel") fail("only bilinear resizing with half_pixel coordinates");
        const sizes = consts.get(n.inputs[3]);
        if (!sizes || sizes.length !== 4) fail("output size must be given by `sizes`");
        const [, c, h, w] = sizes;
        if (c !== tensors[x].c) fail("resize changes the channel count");
        // The runtime resizes "to the size of tensor T", so that the model
        // runs at any input size. T is the tensor the result is
        // concatenated with or added to, or else the input.
        const user = g.nodes.find((m) => m.inputs.includes(n.outputs[0]) && m.op !== "Cast")
          ?? g.nodes.find((m) => m.op === "Cast" && m.inputs[0] === n.outputs[0]);
        let like = 0;
        const partnerOf = (name) => {
          const m = g.nodes.find((k) => (k.op === "Concat" || k.op === "Add") && k.inputs.includes(name));
          if (!m) return null;
          const other = m.inputs.find((i) => i !== name);
          return ids.get(other) ?? null;
        };
        let partner = partnerOf(n.outputs[0]);
        if (partner === null && user && user.op === "Cast") partner = partnerOf(user.outputs[0]);
        if (partner !== null && tensors[partner].h === h && tensors[partner].w === w) like = partner;
        else if (!(tensors[0].h === h && tensors[0].w === w)) fail(`no tensor of the target size ${h}x${w} to resize like`);
        const out = newTensor(n.outputs[0], c, h, w);
        ops.push([OP.resize, out, x, like]);
        break;
      }
      case "Add": {
        const [a, b] = n.inputs.map((i) => tensorOf(i, n));
        const ta = tensors[a];
        const tb = tensors[b];
        if (ta.c !== tb.c || ta.h !== tb.h || ta.w !== tb.w) fail("addition of tensors of different shapes");
        const out = newTensor(n.outputs[0], ta.c, ta.h, ta.w);
        ops.push([OP.add, out, a, b]);
        break;
      }
      case "Sigmoid": {
        const x = tensorOf(n.inputs[0], n);
        const t = tensors[x];
        const out = newTensor(n.outputs[0], t.c, t.h, t.w);
        ops.push([OP.sigmoid, out, x]);
        break;
      }
      default:
        fail("operator not supported by the matte runtime");
    }
  }
  const output = ids.get(g.outputs[0].name);
  if (output === undefined) throw new Error(`output ${g.outputs[0].name} is not produced`);

  // Header (u32 words), then the tensor table and op table, then fp16 weights at a 64-byte boundary.
  const header = [FORMAT_VERSION, trainSize, tensors.length, ops.length, 0, output];
  const f32bits = (v) => new Uint32Array(new Float32Array([v]).buffer)[0];
  for (const m of mean) header.push(f32bits(m));
  for (const s of std) header.push(f32bits(s));
  const words = header.length + 2 + tensors.length + ops.length * OP_WORDS;
  const headerBytes = 8 + 4 + 4 * words;
  const weightsOffset = Math.ceil(headerBytes / 64) * 64;
  const total = weightsOffset + 2 * wlen;
  const out = new Uint8Array(total);
  out.set(MAGIC, 0);
  const dv = new DataView(out.buffer);
  let p = 8;
  const put = (v) => { dv.setUint32(p, v >>> 0, true); p += 4; };
  put(words);
  for (const v of header) put(v);
  put(weightsOffset);
  put(2 * wlen);
  for (const t of tensors) put(t.c);
  for (const op of ops) {
    for (let i = 0; i < OP_WORDS; i++) put(op[i] ?? 0);
  }
  let q = weightsOffset;
  for (const piece of weights) {
    for (let i = 0; i < piece.length; i++, q += 2) dv.setUint16(q, piece[i], true);
  }
  const count = (k) => ops.filter((o) => o[0] === k).length;
  const info = {
    trainSize,
    tensors: tensors.length,
    ops: ops.length,
    convs: count(OP.conv),
    parameters: wlen,
    bytes: total,
    outputSize: [tensors[output].h, tensors[output].w],
  };
  return { bytes: out, info };
}

// ---- command line ----

const isMain = typeof process !== "undefined" && process.argv?.[1] && import.meta.url === new URL(`file://${process.argv[1]}`).href;
if (isMain) {
  const [, , from, to] = process.argv;
  if (!from || !to) {
    console.error("usage: node convert.mjs model.onnx model.matte");
    process.exit(2);
  }
  const { readFileSync, writeFileSync } = await import("node:fs");
  const { bytes, info } = convertOnnx(readFileSync(from));
  writeFileSync(to, bytes);
  console.log(JSON.stringify(info));
}
