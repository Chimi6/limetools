// limetools imagefx: the JavaScript side of the module's contract.
// No bundler and no dependencies; an ES module that works in a page, a
// worker, or node.
//
//   import { ImageFx } from "./imagefx.js";
//   const fx = await ImageFx.load(new URL("./imagefx.wasm", import.meta.url));
//
//   // An animated GIF from RGBA frames (ImageData or Uint8(Clamped)Array):
//   const gif = fx.createGif(width, height, { dither: "floyd-steinberg", quality: 90 });
//   for (const f of frames) gif.observe(f);          // global palette from every frame
//   for (const f of frames) gif.addFrame(f, { delay: 66 });
//   const bytes = gif.finish();                      // Uint8Array, a complete .gif
//
//   // One image to <= 256 colours:
//   const { palette, indices } = fx.quantize(imageData, { colors: 64 });
//
//   // A lossless PNG, or an animated PNG:
//   const png = fx.encodePng(imageData, { effort: 9 });
//   const apng = fx.createApng(width, height, { effort: 9 });
//   for (const f of frames) apng.addFrame(f, { delay: 100 });
//   const bytes = apng.finish();
//
//   // Any GIF, PNG or APNG back to RGBA frames, composited as browsers do:
//   const { width, height, frames } = fx.decode(bytes);   // frames[i].rgba, .delay
//
// Pixels are copied once into the module's memory; to skip even that,
// write a frame straight into `gif.frame()` (a view of the module's input
// buffer, e.g. with VideoFrame.copyTo or WebGL readPixels) and call
// `addFrame()` with no pixels.
//
// A call that traps (out of memory) leaves the module's state broken, so the
// instance is dropped and a fresh one made from the compiled module; that
// call throws, open GIF writers stop working, and later calls work as before.

export const DITHER = ["none", "floyd-steinberg", "atkinson", "bayer", "blue-noise"];

function ditherCode(name = "floyd-steinberg") {
  const alias = { fs: "floyd-steinberg", "blue": "blue-noise", "bluenoise": "blue-noise", false: "none" };
  const code = DITHER.indexOf(alias[name] ?? name);
  if (code < 0) throw new RangeError(`unknown dither ${name} (one of ${DITHER.join(", ")})`);
  return code;
}

function strength(options) {
  const s = options.ditherStrength ?? 1;
  return Math.round(Math.min(1, Math.max(0, s)) * 100);
}

function int(value, name, min, max) {
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new RangeError(`${name} must be an integer from ${min} to ${max}, got ${value}`);
  }
  return value;
}

/** RGBA pixels and size from an ImageData-like object or (pixels, w, h). */
function image(pixels, width, height, options) {
  if (pixels && typeof pixels === "object" && "data" in pixels && "width" in pixels) {
    return { data: pixels.data, width: pixels.width, height: pixels.height, options: (width && typeof width === "object" ? width : options) ?? {} };
  }
  return { data: pixels, width, height, options: options ?? {} };
}

/** A palette as RGB bytes: from RGB or RGBA bytes, or an array of [r, g, b]. */
function rgbPalette(palette, rgba) {
  if (Array.isArray(palette)) return Uint8Array.from(palette.flatMap((c) => [c[0], c[1], c[2]]));
  if (rgba) {
    const out = new Uint8Array((palette.length / 4) * 3);
    for (let i = 0, j = 0; i < palette.length; i += 4, j += 3) out.set(palette.subarray(i, i + 3), j);
    return out;
  }
  return palette;
}

/** A palette as RGBA bytes: from RGBA bytes or an array of [r, g, b, a?]. */
function rgbaPalette(palette) {
  if (Array.isArray(palette)) return Uint8Array.from(palette.flatMap((c) => [c[0], c[1], c[2], c[3] ?? 255]));
  return palette;
}

export class ImageFx {
  /** `source` is a URL, a Response, an ArrayBuffer, or a Uint8Array of `imagefx.wasm`. */
  static async load(source) {
    let bytes;
    if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
      bytes = source;
    } else {
      const response = source instanceof Response ? source : await fetch(source);
      if (!response.ok) {
        throw new Error(`could not load imagefx.wasm: ${response.status} ${response.statusText}`);
      }
      bytes = await response.arrayBuffer();
    }
    const { module, instance } = await WebAssembly.instantiate(bytes, {});
    return new ImageFx(instance, module);
  }

  constructor(instance, module) {
    this.exports = instance.exports;
    this.module = module;
    this.generation = 0;
  }

  /** The module's version, e.g. "0.1.0". */
  get version() {
    const e = this.exports;
    return new TextDecoder().decode(new Uint8Array(e.memory.buffer, e.version_ptr() >>> 0, e.version_len() >>> 0));
  }

  /**
   * Quantises one image to at most `colors` colours (2 to 256; one fewer if
   * it has transparent pixels). Options: `colors` (256), `speed` (1 best to
   * 10 fastest, 4), `dither` (a name from DITHER, "floyd-steinberg"),
   * `ditherStrength` (0 to 1). Returns `{ palette, indices, transparentIndex,
   * exact, width, height }`: `palette` is RGBA bytes (the transparent entry,
   * if any, last with alpha 0), `indices` one byte a pixel, `exact` true when
   * no colour was lost.
   */
  quantize(pixels, width, height, options) {
    const img = image(pixels, width, height, options);
    const o = img.options;
    this.#input(img, 0).set(img.data);
    const colors = int(o.colors ?? 256, "colors", 2, 256);
    const speed = int(o.speed ?? 4, "speed", 1, 10);
    const r = this.#call(() => this.exports.quantize(img.width, img.height, colors, speed, ditherCode(o.dither), strength(o)));
    return this.#indexed(r, img);
  }

  /**
   * Maps one image to a given palette (RGB or RGBA bytes, or an array of
   * [r, g, b]; at most 256 colours, 255 if the image has transparent
   * pixels, whose index is then `palette.length`). Options: `dither`
   * ("none" by default: colours already in the palette map exactly),
   * `ditherStrength`, `paletteFormat` ("rgba" when RGBA bytes are given).
   */
  remap(pixels, width, height, palette, options) {
    if (pixels && typeof pixels === "object" && "data" in pixels && "width" in pixels) {
      options = palette;
      palette = width;
      ({ width, height } = pixels);
      pixels = pixels.data;
    }
    options ??= {};
    const rgb = rgbPalette(palette, options.paletteFormat === "rgba");
    const colors = rgb.length / 3;
    int(colors, "palette size", 1, 256);
    const img = { data: pixels, width, height };
    this.#input(img, rgb.length).set(pixels);
    this.#view(this.exports.input(0) + width * height * 4, rgb.length).set(rgb);
    const r = this.#call(() => this.exports.remap(width, height, colors, ditherCode(options.dither ?? "none"), strength(options)));
    return this.#indexed(r, img);
  }

  /**
   * An animated-GIF writer for RGBA frames. Options: `colors` (2 to 256),
   * `speed` (1 to 10), `quality` (1 to 100: below 100, pixels keep the
   * colour already on screen when it is nearly as good, for smaller files
   * and steadier dithering; 90 by default), `dither`, `ditherStrength`,
   * `palette` ("global": one palette from the frames given to `observe`, or
   * the first frame; "per-frame": a palette per frame, of the pixels it
   * changes), `repeat` (0 loop forever, -1 play once, n repeat n more
   * times), `optimize` (false writes every frame whole), `lossy` (0 none to
   * 200: near colours are written where that compresses better, each at
   * most 0.3 x `lossy` levels off; needs `optimize`).
   */
  createGif(width, height, options = {}) {
    int(width, "width", 1, 65535);
    int(height, "height", 1, 65535);
    const flags = (options.palette === "per-frame" ? 1 : 0) | (options.optimize === false ? 2 : 0) | (int(options.lossy ?? 0, "lossy", 0, 200) << 8);
    const handle = this.#call(() =>
      this.exports.anim_new(
        width,
        height,
        int(options.colors ?? 256, "colors", 2, 256),
        int(options.speed ?? 4, "speed", 1, 10),
        int(options.quality ?? 90, "quality", 1, 100),
        ditherCode(options.dither),
        strength(options),
        flags,
        int(options.repeat ?? 0, "repeat", -1, 65535),
      ),
    );
    if (handle < 0) throw new RangeError("could not create the GIF writer");
    return new GifWriter(this, handle, width, height, false);
  }

  /**
   * A GIF writer for frames that are already palette indices (pixel art):
   * nothing is quantised or dithered, colours are written exactly. Options:
   * `palette` (global palette: RGB or RGBA bytes or [r, g, b] arrays; omit
   * to give each frame its own), `paletteFormat`, `transparentIndex` (the
   * index meaning transparent, or -1), `repeat`, `optimize`, `lossy` (as
   * `createGif`).
   */
  createIndexedGif(width, height, options = {}) {
    int(width, "width", 1, 65535);
    int(height, "height", 1, 65535);
    let colors = 0;
    if (options.palette) {
      const rgb = rgbPalette(options.palette, options.paletteFormat === "rgba");
      colors = int(rgb.length / 3, "palette size", 1, 256);
      this.#view(this.#call(() => this.exports.input(rgb.length)), rgb.length).set(rgb);
    }
    const flags = (options.optimize === false ? 2 : 0) | (int(options.lossy ?? 0, "lossy", 0, 200) << 8);
    const handle = this.#call(() =>
      this.exports.gif_new(width, height, colors, options.transparentIndex ?? -1, flags, int(options.repeat ?? 0, "repeat", -1, 65535)),
    );
    if (handle < 0) throw new RangeError("could not create the GIF writer");
    return new GifWriter(this, handle, width, height, true);
  }

  /**
   * A lossless PNG of one RGBA image (ImageData, or pixels with width and
   * height). Every pixel decodes to exactly the bytes given. Options:
   * `effort` (0 stored to 9 smallest, 6), `palette` (RGBA bytes or [r, g,
   * b, a] arrays: colours to put first, in this order, when the image
   * fits a palette; with `paletteMode: "exact"`, exactly the palette to
   * write), `truecolor` (never a palette). Returns a Uint8Array.
   */
  encodePng(pixels, width, height, options) {
    const img = image(pixels, width, height, options);
    const png = this.createApng(img.width, img.height, img.options);
    try {
      png.addFrame(img.data, { delay: 0 });
      return png.finish();
    } finally {
      png.free();
    }
  }

  /**
   * An animated-PNG writer (one frame makes a plain PNG). Options: those
   * of `encodePng`, `repeat` (0 loop forever, -1 play once, n repeat n more
   * times, as for GIF), `optimize` (false writes every frame whole), and
   * `indexed: true` for frames of palette indices into `palette` (RGBA).
   */
  createApng(width, height, options = {}) {
    int(width, "width", 1, 65535);
    int(height, "height", 1, 65535);
    let colors = 0;
    if (options.palette) {
      const rgba = rgbaPalette(options.palette);
      colors = int(rgba.length / 4, "palette size", 1, 256);
      this.#view(this.#call(() => this.exports.input(rgba.length)), rgba.length).set(rgba);
    }
    if (options.indexed && !colors) throw new RangeError("an indexed APNG needs its palette");
    const exact = options.indexed || options.paletteMode === "exact";
    const flags = (colors && !exact ? 1 : 0) | (options.optimize === false ? 2 : 0) | (options.truecolor ? 4 : 0);
    const repeat = int(options.repeat ?? 0, "repeat", -1, 65535);
    const plays = repeat === 0 ? 0 : repeat + 1;
    const handle = this.#call(() => this.exports.png_new(width, height, colors, int(options.effort ?? 6, "effort", 0, 9), flags, plays));
    if (handle < 0) throw new RangeError("could not create the PNG writer");
    return new PngWriter(this, handle, width, height, !!options.indexed);
  }

  /**
   * Decodes a GIF, PNG or APNG (bytes: Uint8Array or ArrayBuffer). Returns
   * `{ format: "gif" | "png", width, height, repeat, comments, frames }`;
   * each frame is `{ rgba, delay, x, y, width, height, dispose, blend,
   * transparentIndex }`, `rgba` the whole picture as browsers show it
   * while that frame is up, `delay` in ms as written (0 stays 0). Options:
   * `maxPixels` (2^28), `maxFrames`, and `raw: true` (GIF only) for the
   * file's own frames instead: `indices` (one byte a pixel of the frame's
   * rectangle) and `palette` (RGB bytes) in place of `rgba`.
   */
  decode(bytes, options = {}) {
    const reader = this.openImage(bytes, options);
    try {
      const frames = [];
      const max = options.maxFrames ?? Infinity;
      while (frames.length < max) {
        const f = options.raw ? reader.nextRaw() : reader.next();
        if (!f) break;
        frames.push(f);
      }
      const { format, width, height, repeat, comments } = reader;
      return { format, width, height, repeat, comments, frames };
    } finally {
      reader.free();
    }
  }

  /**
   * Opens a GIF, PNG or APNG to read frame by frame (`next()`, `nextRaw()`,
   * `rewind()`, `free()`), for files too big to hold every frame. Throws
   * a RangeError for a file that is not one (or too large).
   */
  openImage(bytes, options = {}) {
    const data = bytes instanceof ArrayBuffer ? new Uint8Array(bytes) : bytes;
    const ptr = this.#call(() => this.exports.input(data.length));
    this.#view(ptr, data.length).set(data);
    const max = int(options.maxPixels ?? 2 ** 28, "maxPixels", 1, 2 ** 32 - 1);
    const handle = this.#call(() => this.exports.decode_open(data.length, max >>> 0));
    if (handle < 0) {
      const why = { [-2]: "not a GIF or PNG", [-3]: "a broken image header", [-4]: "no image in the file", [-5]: "larger than maxPixels" }[handle] ?? "unreadable";
      throw new RangeError(`could not decode: ${why}`);
    }
    return new ImageReader(this, handle);
  }

  #view(ptr, length) {
    return new Uint8Array(this.exports.memory.buffer, ptr >>> 0, length);
  }

  /** The input buffer sized for an RGBA image plus `extra` bytes. */
  #input(img, extra) {
    const { width, height, data } = img;
    int(width, "width", 1, 65535);
    int(height, "height", 1, 65535);
    const length = width * height * 4;
    if (!data || data.length !== length) {
      throw new RangeError(`expected ${length} bytes of RGBA for ${width}x${height}, got ${data?.length}`);
    }
    const ptr = this.#call(() => this.exports.input(length + extra));
    return this.#view(ptr, length);
  }

  #indexed(r, img) {
    if (r < 0) throw new RangeError("bad image or palette size");
    const n = r & 0xffff;
    const out = this.#view(this.exports.output_ptr(), this.exports.output_len()).slice();
    const palette = out.subarray(0, n * 4);
    let transparentIndex = -1;
    for (let i = 0; i < n; i++) if (palette[i * 4 + 3] === 0) transparentIndex = i;
    return { palette, indices: out.subarray(n * 4), transparentIndex, exact: (r >> 16) === 1, width: img.width, height: img.height };
  }

  /** @internal */
  call(f) {
    return this.#call(f);
  }

  /** @internal */
  view(ptr, length) {
    return this.#view(ptr, length);
  }

  #call(f) {
    try {
      return f();
    } catch (error) {
      // A trap: nothing more is called on this instance.
      this.exports = new WebAssembly.Instance(this.module, {}).exports;
      this.generation++;
      throw new Error(`the imagefx module crashed (${error.message}) and was reloaded`);
    }
  }
}

/** Streams a GIF out of the module, frame by frame. */
export class GifWriter {
  constructor(fx, handle, width, height, indexed) {
    this.fx = fx;
    this.handle = handle;
    this.width = width;
    this.height = height;
    this.indexed = indexed;
    this.generation = fx.generation;
    this.frames = 0;
  }

  #live() {
    if (this.handle < 0) throw new Error("this GIF writer is finished");
    if (this.generation !== this.fx.generation) throw new Error("the imagefx module was reloaded; this GIF writer is gone");
  }

  /**
   * The module's input buffer for the next frame (RGBA, or one index a pixel
   * for an indexed writer): write into it, then call `observe()` or
   * `addFrame()` without pixels. Valid until the next call into the module.
   */
  frame() {
    this.#live();
    const length = this.width * this.height * (this.indexed ? 1 : 4);
    const ptr = this.fx.call(() => this.fx.exports.input(length));
    return new Uint8ClampedArray(this.fx.exports.memory.buffer, ptr >>> 0, length);
  }

  #put(pixels, extra = 0) {
    const length = this.width * this.height * (this.indexed ? 1 : 4);
    if (pixels && typeof pixels === "object" && "data" in pixels && "width" in pixels) {
      if (pixels.width !== this.width || pixels.height !== this.height) {
        throw new RangeError(`frame is ${pixels.width}x${pixels.height}, the GIF is ${this.width}x${this.height}`);
      }
      pixels = pixels.data;
    }
    const ptr = this.fx.call(() => this.fx.exports.input(length + extra));
    if (pixels) {
      if (pixels.length !== length) throw new RangeError(`expected ${length} bytes a frame, got ${pixels.length}`);
      this.fx.view(ptr, length).set(pixels);
    }
    return ptr;
  }

  /** Adds an RGBA frame's colours to the global palette (before the first addFrame). */
  observe(pixels) {
    this.#live();
    if (this.indexed) throw new Error("observe is for RGBA writers");
    this.#put(pixels);
    if (this.fx.call(() => this.fx.exports.anim_observe(this.handle)) < 0) throw new Error("observe failed");
  }

  /**
   * Adds a frame shown for `delay` milliseconds (100 by default). For an
   * indexed writer, `pixels` are indices, and `palette` / `transparentIndex`
   * may give this frame its own palette.
   */
  addFrame(pixels, options = {}) {
    this.#live();
    const delay = Math.max(0, Math.round(options.delay ?? 100));
    let r;
    if (this.indexed) {
      let rgb = null;
      if (options.palette) rgb = rgbPalette(options.palette, options.paletteFormat === "rgba");
      const ptr = this.#put(pixels, rgb ? rgb.length : 0);
      const colors = rgb ? int(rgb.length / 3, "palette size", 1, 256) : 0;
      if (rgb) this.fx.view(ptr + this.width * this.height, rgb.length).set(rgb);
      r = this.fx.call(() => this.fx.exports.gif_push(this.handle, colors, options.transparentIndex ?? -1, delay));
    } else {
      this.#put(pixels);
      r = this.fx.call(() => this.fx.exports.anim_push(this.handle, delay));
    }
    if (r < 0) throw new Error("addFrame failed");
    this.frames++;
  }

  /** The GIF bytes written since the last take (a copy). */
  take() {
    this.#live();
    const n = this.fx.call(() => this.fx.exports.gif_take(this.handle));
    if (n < 0) throw new Error("take failed");
    return this.fx.view(this.fx.exports.output_ptr(), n).slice();
  }

  /** Ends the GIF and returns the bytes not yet taken. The writer is freed. */
  finish() {
    this.#live();
    const n = this.fx.call(() => this.fx.exports.gif_finish(this.handle));
    this.handle = -1;
    if (n < 0) throw new Error("finish failed");
    return this.fx.view(this.fx.exports.output_ptr(), n).slice();
  }

  /** Drops the writer without finishing. */
  free() {
    if (this.handle >= 0 && this.generation === this.fx.generation) this.fx.exports.gif_free(this.handle);
    this.handle = -1;
  }
}

/** Writes a PNG or APNG: frames are held, encoded on `finish`. */
export class PngWriter {
  constructor(fx, handle, width, height, indexed) {
    this.fx = fx;
    this.handle = handle;
    this.width = width;
    this.height = height;
    this.indexed = indexed;
    this.generation = fx.generation;
    this.frames = 0;
  }

  #live() {
    if (this.handle < 0) throw new Error("this PNG writer is finished");
    if (this.generation !== this.fx.generation) throw new Error("the imagefx module was reloaded; this PNG writer is gone");
  }

  /** Adds a frame (RGBA, or indices for an indexed writer) shown for `delay` ms (100). */
  addFrame(pixels, options = {}) {
    this.#live();
    if (pixels && typeof pixels === "object" && "data" in pixels && "width" in pixels) {
      if (pixels.width !== this.width || pixels.height !== this.height) {
        throw new RangeError(`frame is ${pixels.width}x${pixels.height}, the PNG is ${this.width}x${this.height}`);
      }
      pixels = pixels.data;
    }
    const length = this.width * this.height * (this.indexed ? 1 : 4);
    if (!pixels || pixels.length !== length) throw new RangeError(`expected ${length} bytes a frame, got ${pixels?.length}`);
    const ptr = this.fx.call(() => this.fx.exports.input(length));
    this.fx.view(ptr, length).set(pixels);
    const delay = Math.max(0, Math.round(options.delay ?? 100));
    if (this.fx.call(() => this.fx.exports.png_push(this.handle, delay, this.indexed ? 1 : 0)) < 0) throw new Error("addFrame failed");
    this.frames++;
  }

  /** Encodes and returns the file (Uint8Array). The writer is freed. */
  finish() {
    this.#live();
    const n = this.fx.call(() => this.fx.exports.gif_finish(this.handle));
    this.handle = -1;
    if (n < 0) throw new Error("finish failed");
    return this.fx.view(this.fx.exports.output_ptr(), n).slice();
  }

  /** Drops the writer without finishing. */
  free() {
    if (this.handle >= 0 && this.generation === this.fx.generation) this.fx.exports.gif_free(this.handle);
    this.handle = -1;
  }
}

/** Reads a GIF, PNG or APNG frame by frame. */
export class ImageReader {
  constructor(fx, handle) {
    this.fx = fx;
    this.handle = handle;
    this.generation = fx.generation;
    const n = fx.call(() => fx.exports.decode_info(handle));
    const out = fx.view(fx.exports.output_ptr(), n).slice();
    const v = new DataView(out.buffer);
    const u = (i) => v.getUint32(i * 4, true);
    this.format = u(0) === 1 ? "gif" : "png";
    this.width = u(1);
    this.height = u(2);
    this.frameCount = u(3);
    this.repeat = v.getInt32(16, true);
    this.comments = [];
    let o = 24;
    for (let k = 0; k < u(5); k++) {
      const len = v.getUint32(o, true);
      this.comments.push(new TextDecoder().decode(out.subarray(o + 4, o + 4 + len)));
      o += 4 + len;
    }
  }

  #live() {
    if (this.handle < 0) throw new Error("this image reader is closed");
    if (this.generation !== this.fx.generation) throw new Error("the imagefx module was reloaded; this reader is gone");
  }

  #meta(n) {
    const out = this.fx.view(this.fx.exports.output_ptr(), n).slice();
    const v = new DataView(out.buffer);
    const u = (i) => v.getUint32(i * 4, true);
    const t = u(8);
    return {
      frame: { index: u(0), x: u(1), y: u(2), width: u(3), height: u(4), delay: u(5), dispose: u(6), blend: u(7), transparentIndex: t === 0xffffffff ? -1 : t },
      rest: out.subarray(36),
    };
  }

  /** The next frame composited (`rgba`: the whole picture), or null at the end. */
  next() {
    this.#live();
    const r = this.fx.call(() => this.fx.exports.decode_next(this.handle));
    if (r === -2) return null;
    if (r < 0) throw new Error("decode failed");
    const { frame } = this.#meta(36);
    const ptr = this.fx.exports.decode_canvas(this.handle);
    frame.rgba = new Uint8ClampedArray(this.fx.view(ptr, this.width * this.height * 4).slice().buffer);
    return frame;
  }

  /** GIF only: the next frame as the file has it (`indices`, `palette` RGB), or null. */
  nextRaw() {
    this.#live();
    const r = this.fx.call(() => this.fx.exports.decode_raw(this.handle));
    if (r === -2) return null;
    if (r === -3) throw new Error("raw frames are for GIF files");
    if (r < 0) throw new Error("decode failed");
    const len = this.fx.exports.output_len();
    const { frame, rest } = this.#meta(len);
    const colors = new DataView(rest.buffer, rest.byteOffset, 4).getUint32(0, true);
    frame.palette = rest.slice(4, 4 + colors * 3);
    frame.indices = rest.slice(4 + colors * 3);
    return frame;
  }

  /** Back to the first frame. */
  rewind() {
    this.#live();
    this.fx.call(() => this.fx.exports.decode_rewind(this.handle));
  }

  free() {
    if (this.handle >= 0 && this.generation === this.fx.generation) this.fx.exports.gif_free(this.handle);
    this.handle = -1;
  }
}
