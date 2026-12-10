// limetools barcode: the JavaScript side of the module's contract.
// No bundler and no dependencies; an ES module that works in a page, a
// worker, or node.
//
//   import { BarcodeReader } from "./barcode.js";
//   const reader = await BarcodeReader.load(new URL("./barcode.wasm", import.meta.url));
//   const found = reader.decode(ctx.getImageData(0, 0, w, h));
//   // [{ format: "ean_13", text: "5901234123457", rawValue, bytes, gs1,
//   //    cornerPoints: [{x, y} x4], boundingBox: {x, y, width, height}, lines }]
//   // A QR code also has `qr: { version, ecLevel, mask, mirrored, inverted,
//   // sequence: { index, total, parity } | null, corrected }`; its text is
//   // decoded here from the symbol's bytes and character sets (Shift JIS for
//   // Kanji, ECI-named sets) with TextDecoder.
//
// Each result carries both this module's names (`text`, `corners`) and the
// Shape Detection API's (`rawValue`, `cornerPoints`, `boundingBox`), so it
// can stand in for a `DetectedBarcode` from `BarcodeDetector.detect()`.
//
// Pixels are copied once into the module's memory (a buffer kept from frame
// to frame); for a camera, write each frame straight into `frame(w, h)`
// and call `decodeFrame(w, h)` to skip even that copy's allocation.
//
// A call that traps (out of memory) leaves the module's state broken, so the
// instance is dropped and a fresh one made from the compiled module; that
// call throws, and later calls work as before.

export const FORMATS = ["ean_13", "ean_8", "upc_a", "upc_e", "code_128", "code_39", "itf", "codabar", "qr_code"];

export class BarcodeReader {
  /** `source` is a URL, a Response, an ArrayBuffer, or a Uint8Array of `barcode.wasm`. */
  static async load(source) {
    let bytes;
    if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
      bytes = source;
    } else {
      const response = source instanceof Response ? source : await fetch(source);
      if (!response.ok) {
        throw new Error(`could not load barcode.wasm: ${response.status} ${response.statusText}`);
      }
      bytes = await response.arrayBuffer();
    }
    const { module, instance } = await WebAssembly.instantiate(bytes, {});
    return new BarcodeReader(instance, module);
  }

  constructor(instance, module) {
    this.exports = instance.exports;
    this.module = module;
  }

  /** The module's version, e.g. "0.1.0". */
  get version() {
    const e = this.exports;
    return new TextDecoder().decode(new Uint8Array(e.memory.buffer, e.version_ptr() >>> 0, e.version_len() >>> 0));
  }

  /**
   * Decodes an `ImageData`, or RGBA pixels (`Uint8Array` or
   * `Uint8ClampedArray`, `width * height * 4` bytes) with their size.
   * Options: `formats` (names from FORMATS; all by default), `tryHarder`
   * (more angles and lines, for still images; leave off for live frames),
   * `gray` (the pixels are one byte each, not RGBA).
   */
  decode(pixels, width, height, options = {}) {
    if (pixels && typeof pixels === "object" && "data" in pixels && "width" in pixels) {
      options = width && typeof width === "object" ? width : options;
      ({ width, height } = pixels);
      pixels = pixels.data;
    }
    const bytesPerPixel = options.gray ? 1 : 4;
    const length = width * height * bytesPerPixel;
    if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0) {
      throw new RangeError("width and height must be positive integers");
    }
    if (pixels.length !== length) {
      throw new RangeError(`expected ${length} bytes for ${width}x${height}, got ${pixels.length}`);
    }
    this.frame(width, height, options).set(pixels);
    return this.decodeFrame(width, height, options);
  }

  /**
   * The module's own pixel buffer for a `width` by `height` frame (RGBA, or
   * one byte a pixel with `{ gray: true }`), to write a frame into before
   * `decodeFrame`. Valid until the next call into the module.
   */
  frame(width, height, options = {}) {
    const length = width * height * (options.gray ? 1 : 4);
    const ptr = this.#call(() => this.exports.frame(length)) >>> 0;
    return new Uint8ClampedArray(this.exports.memory.buffer, ptr, length);
  }

  /** Decodes the pixels written into `frame(width, height)`. */
  decodeFrame(width, height, options = {}) {
    let mask = 0;
    for (const name of options.formats ?? FORMATS) {
      const bit = FORMATS.indexOf(name);
      if (bit < 0) throw new RangeError(`unknown barcode format ${name}`);
      mask |= 1 << bit;
    }
    const flags = (options.tryHarder ? 1 : 0) | (options.gray ? 2 : 0);
    const count = this.#call(() => this.exports.decode(width, height, mask, flags));
    if (count < 0) throw new RangeError("frame buffer smaller than the size given");
    const e = this.exports;
    const json = new TextDecoder().decode(new Uint8Array(e.memory.buffer, e.result_ptr() >>> 0, e.result_len() >>> 0));
    return JSON.parse(json).map(toResult);
  }

  #call(f) {
    try {
      return f();
    } catch (error) {
      // A trap: nothing more is called on this instance.
      this.exports = new WebAssembly.Instance(this.module, {}).exports;
      throw new Error(`the barcode module crashed (${error.message}) and was reloaded`);
    }
  }
}

function toResult(r) {
  const cornerPoints = r.corners.map(([x, y]) => ({ x, y }));
  const xs = cornerPoints.map((p) => p.x);
  const ys = cornerPoints.map((p) => p.y);
  const x = Math.min(...xs);
  const y = Math.min(...ys);
  const bytes = Uint8Array.from(r.bytes);
  const text = r.qr ? qrText(bytes, r.qr.chunks) : r.text;
  const result = {
    format: r.format,
    text,
    rawValue: text,
    bytes,
    gs1: r.gs1,
    corners: cornerPoints,
    cornerPoints,
    boundingBox: { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y },
    lines: r.lines,
  };
  if (r.qr) {
    const q = r.qr;
    result.qr = {
      version: q.version,
      ecLevel: q.ec,
      mask: q.mask,
      mirrored: q.mirrored,
      inverted: q.inverted,
      sequence: q.sequence && { index: q.sequence[0], total: q.sequence[1], parity: q.sequence[2] },
      corrected: q.corrected,
    };
  }
  return result;
}

const decoders = new Map();

/** A QR code's bytes as text, each run in its character set. */
function qrText(bytes, chunks) {
  let text = "";
  for (const [label, start, end] of chunks) {
    const part = bytes.subarray(start, end);
    let decoder = decoders.get(label);
    if (decoder === undefined && label !== "latin1") {
      try {
        decoder = new TextDecoder(label);
      } catch {
        decoder = null; // a set this browser lacks: read as ISO-8859-1
      }
      decoders.set(label, decoder);
    }
    text += decoder ? decoder.decode(part) : String.fromCharCode(...part);
  }
  return text;
}

// ---------------------------------------------------------------------------
// Writing codes: barcode-encode-qr.wasm (QR) and barcode-encode-1d.wasm (the
// 1D formats), or any build with the encoder's exports.
//
//   import { BarcodeWriter } from "./barcode.js";
//   const writer = await BarcodeWriter.load(new URL("./barcode-encode-qr.wasm", import.meta.url));
//   const qr = writer.qr("https://example.com", { ecLevel: "M" });
//   // { version, ecLevel, mask, size, dataBits, capacityBits, modules,
//   //   isDark(row, col), kind(row, col) }  kind: a name from KINDS
//   const bars = (await BarcodeWriter.load(oneDUrl)).linear("ean_13", "400638133393");
//   // { format, text: "4006381333931", widths: [1, 1, 1, ...], guards, quiet: [11, 7], modules: 95 }

/** What each module of a QR symbol is (`qr.kind(row, col)`; bits 1-3 of `qr.modules`). */
export const KINDS = ["data", "finder", "separator", "timing", "alignment", "format", "version", "dark"];

const LEVELS = "LMQH";

export class BarcodeWriter {
  /** `source` is a URL, a Response, an ArrayBuffer, or a Uint8Array of an encoder build. */
  static async load(source) {
    const { module, instance } = await instantiate(source);
    return new BarcodeWriter(instance, module);
  }

  constructor(instance, module) {
    this.exports = instance.exports;
    this.module = module;
  }

  /** The module's version, e.g. "0.3.0". */
  get version() {
    const e = this.exports;
    return new TextDecoder().decode(new Uint8Array(e.memory.buffer, e.version_ptr() >>> 0, e.version_len() >>> 0));
  }

  /** Whether this build writes QR codes (`qr`) and 1D codes (`linear`). */
  get writesQr() {
    return typeof this.exports.qr_encode === "function";
  }

  get writesLinear() {
    return typeof this.exports.linear_encode === "function";
  }

  /**
   * Encodes `data` (a string, written as UTF-8 in the fewest bits any mix of
   * numeric, alphanumeric and byte segments takes; or a Uint8Array, as
   * binary) as a QR code. Options: `ecLevel` ("L", "M" default, "Q", "H"),
   * `minVersion`, `maxVersion` (1 to 40; equal to fix the version), `mask`
   * (0 to 7, or "auto"), `boostEcl` (raise the level while the version
   * still holds the data), `eci` (true for UTF-8's ECI 26, or a number),
   * `kanji` (true: write characters Shift JIS has in Kanji mode, 13 bits
   * each instead of 24; the map comes from the browser's TextDecoder).
   * Throws a RangeError when the data does not fit or an option is wrong.
   */
  qr(data, options = {}) {
    const e = this.exports;
    if (!this.writesQr) throw new Error("this build of the barcode module has no QR encoder");
    const binary = typeof data !== "string";
    const bytes = binary ? data : new TextEncoder().encode(data);
    const pairs = options.kanji && !binary ? kanjiPairs(data) : [];
    const at = (bytes.length + 3) & ~3;
    const total = at + pairs.length * 4;
    const ptr = this.#call(() => e.enc_input(total)) >>> 0;
    new Uint8Array(e.memory.buffer, ptr, bytes.length).set(bytes);
    const view = new DataView(e.memory.buffer, ptr + at, pairs.length * 4);
    pairs.forEach((v, i) => view.setUint32(i * 4, v, true));
    const ec = LEVELS.indexOf(options.ecLevel ?? "M");
    const mask = options.mask === undefined || options.mask === "auto" ? -1 : options.mask;
    if (ec < 0 || !(Number.isInteger(mask) && mask >= -1 && mask <= 7)) {
      throw new RangeError(`bad ecLevel ${options.ecLevel} or mask ${options.mask}`);
    }
    const eci = options.eci === true ? 26 : typeof options.eci === "number" ? options.eci : -1;
    const flags = (binary ? 1 : 0) | (options.boostEcl ? 2 : 0);
    const n = this.#call(() => e.qr_encode(bytes.length, ec, options.minVersion ?? 1, options.maxVersion ?? 40, mask, flags, eci, pairs.length / 2));
    if (n === -2) {
      throw new RangeError(`too much data for a QR code at level ${LEVELS[ec]}${options.maxVersion ? ` up to version ${options.maxVersion}` : ""}`);
    }
    if (n < 0) throw new RangeError("the data or options cannot be written as a QR code");
    const modules = new Uint8Array(e.memory.buffer, e.qr_modules() >>> 0, n * n).slice();
    const info = e.qr_info() >>> 0;
    const bits = e.qr_bits() >>> 0;
    return {
      version: info & 0xff,
      ecLevel: LEVELS[(info >> 8) & 3],
      mask: (info >> 12) & 7,
      size: n,
      dataBits: bits & 0xffff,
      capacityBits: bits >>> 16,
      modules,
      isDark: (row, col) => (modules[row * n + col] & 1) === 1,
      kind: (row, col) => KINDS[(modules[row * n + col] >> 1) & 7],
    };
  }

  /**
   * Encodes `text` as a 1D `format` (a FORMATS name but "qr_code"). Options:
   * `check` (Code 39's modulo-43 character, ITF's GS1 check digit),
   * `fullAscii` (Code 39 of any ASCII text), `gs1` (Code 128 as GS1-128;
   * "\x1d" in the text is FNC1), `wide` (2 to 3, the wide-to-narrow ratio of
   * Code 39, ITF and Codabar; 3 by default). Code 128 takes characters up
   * to U+00FF. Returns `{ format, text, widths, guards, quiet, modules }`:
   * element widths in modules (bar first), the bars drawn long (EAN/UPC
   * guards), the quiet zones the standard asks for, and the total width.
   * Throws a RangeError for text the format cannot hold.
   */
  linear(format, text, options = {}) {
    const e = this.exports;
    if (!this.writesLinear) throw new Error("this build of the barcode module has no 1D encoder");
    const index = FORMATS.indexOf(format);
    if (index < 0 || index > 7) throw new RangeError(`unknown 1D format ${format}`);
    const bytes = typeof text === "string" ? latin1(text) : text;
    const ptr = this.#call(() => e.enc_input(bytes.length)) >>> 0;
    new Uint8Array(e.memory.buffer, ptr, bytes.length).set(bytes);
    const flags = (options.check ? 1 : 0) | (options.fullAscii ? 2 : 0) | (options.gs1 ? 4 : 0);
    const wide = Math.round((options.wide ?? 3) * 10);
    const count = this.#call(() => e.linear_encode(index, bytes.length, flags, wide));
    if (count < 0) throw new RangeError(`"${typeof text === "string" ? text : "(bytes)"}" cannot be written as ${format}`);
    const json = new TextDecoder().decode(new Uint8Array(e.memory.buffer, e.enc_output_ptr() >>> 0, e.enc_output_len() >>> 0));
    const r = JSON.parse(json);
    return { format, ...r, modules: r.widths.reduce((a, b) => a + b, 0) };
  }

  #call(f) {
    try {
      return f();
    } catch (error) {
      this.exports = new WebAssembly.Instance(this.module, {}).exports;
      throw new Error(`the barcode module crashed (${error.message}) and was reloaded`);
    }
  }
}

function latin1(text) {
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c > 255) throw new RangeError(`"${text[i]}" is not in ISO-8859-1, which 1D codes hold`);
    out[i] = c;
  }
  return out;
}

let sjis = null;

/**
 * The (code point, Shift JIS) pairs, sorted, for the characters of `text`
 * that Kanji mode holds. The map is built once from the platform's Shift
 * JIS decoder: every double-byte code of Kanji mode's two ranges decoded
 * in one call, each followed by a newline to keep them apart.
 */
function kanjiPairs(text) {
  if (!sjis) {
    sjis = new Map();
    const codes = [];
    for (const [lo, hi] of [[0x8140, 0x9ffc], [0xe040, 0xebbf]]) {
      for (let c = lo; c <= hi; c++) {
        const t = c & 0xff;
        if (t >= 0x40 && t <= 0xfc && t !== 0x7f) codes.push(c);
      }
    }
    const bytes = new Uint8Array(codes.length * 3);
    codes.forEach((c, i) => { bytes[i * 3] = c >> 8; bytes[i * 3 + 1] = c & 0xff; bytes[i * 3 + 2] = 10; });
    let decoded = [];
    try {
      decoded = new TextDecoder("shift_jis").decode(bytes).split("\n");
    } catch {
      // No Shift JIS decoder here: no Kanji mode.
    }
    if (decoded.length > codes.length) {
      codes.forEach((c, i) => {
        const ch = decoded[i];
        if (ch.length === 1 && ch !== "�" && ch.charCodeAt(0) >= 0x80 && !sjis.has(ch)) sjis.set(ch, c);
      });
    }
  }
  const pairs = new Map();
  for (const ch of text) {
    const c = sjis.get(ch);
    if (c !== undefined) pairs.set(ch.codePointAt(0), c);
  }
  return [...pairs].sort((a, b) => a[0] - b[0]).flat();
}

async function instantiate(source) {
  let bytes;
  if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
    bytes = source;
  } else {
    const response = source instanceof Response ? source : await fetch(source);
    if (!response.ok) throw new Error(`could not load ${response.url}: ${response.status} ${response.statusText}`);
    bytes = await response.arrayBuffer();
  }
  return WebAssembly.instantiate(bytes, {});
}
