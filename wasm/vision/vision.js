// limetools vision: the JavaScript side of the module. No bundler and no
// dependencies; an ES module for a worker (a press takes a tenth of a
// second or more, so keep it off the page's thread), or node.
//
//   import { Vision } from "./vision.js";
//   const vision = await Vision.load(new URL("./vision.wasm", import.meta.url));
//   vision.loadPress(new Uint8Array(await (await fetch("press.ltnet")).arrayBuffer()));
//   vision.picture(ctx.getImageData(0, 0, w, h));
//   const { mask, side } = vision.press(0.5, 0.4);
//   // mask: side * side bytes, the whole picture squeezed to a square
//
// Networks come from convert.mjs, beside this file.

export class Vision {
  /** `source` is a URL, a Response, an ArrayBuffer or a Uint8Array of `vision.wasm`. */
  static async load(source) {
    let bytes = source;
    if (!(source instanceof Uint8Array || source instanceof ArrayBuffer)) {
      const response = source instanceof Response ? source : await fetch(source);
      if (!response.ok) throw new Error(`could not load vision.wasm: ${response.status} ${response.statusText}`);
      bytes = await response.arrayBuffer();
    }
    const { instance } = await WebAssembly.instantiate(bytes, {});
    return new Vision(instance);
  }

  #e;

  constructor(instance) {
    this.#e = instance.exports;
  }

  /** The module's version, e.g. "0.1.0". */
  get version() {
    return this.#text(this.#e.version_ptr(), this.#e.version_len());
  }

  /** Bytes the module holds for its networks and pictures. */
  get bytes() {
    return this.#e.bytes() >>> 0;
  }

  /** Takes a press network (a Uint8Array of a `.ltnet` file). Throws when it is not one. */
  loadPress(file) {
    this.#give(file);
    this.#check(this.#e.load_press());
  }

  /**
   * Takes the picture to press on: an `ImageData`, or its like. The network
   * sees it at 512 x 512, so a copy of about 1024 on the long side is plenty.
   */
  picture({ data, width, height }) {
    if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0 || data.length !== width * height * 4) {
      throw new RangeError("the pixels do not match the size given");
    }
    this.#give(data);
    this.#check(this.#e.picture(width, height));
  }

  /** The mask of the thing at (x, y), both in 0..1 of the picture's width and height. */
  press(x, y) {
    this.#check(this.#e.press(x, y));
    const side = this.#e.side() >>> 0;
    const at = this.#e.mask_ptr() >>> 0;
    return { mask: new Uint8Array(this.#e.memory.buffer).slice(at, at + side * side), side };
  }

  #give(bytes) {
    const at = this.#e.buffer(bytes.length) >>> 0;
    if (!at) throw new Error("out of memory");
    new Uint8Array(this.#e.memory.buffer).set(bytes, at);
  }

  #check(code) {
    if (code < 0) throw new Error(this.#text(this.#e.message_ptr(), this.#e.message_len()));
  }

  #text(ptr, len) {
    return new TextDecoder().decode(new Uint8Array(this.#e.memory.buffer).slice(ptr >>> 0, (ptr >>> 0) + (len >>> 0)));
  }
}
