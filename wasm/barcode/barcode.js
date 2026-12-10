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
