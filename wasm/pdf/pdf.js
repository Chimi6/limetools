// limetools pdf: the JavaScript side of the module's contract.
// No bundler and no dependencies; an ES module that works in a page, a
// worker, or node.
//
//   import { loadPdf } from "./pdf.js";
//   const pdf = await loadPdf();                 // pdf-core.wasm, next to this file
//   const a = pdf.open(bytesA), b = pdf.open(bytesB, { password: "secret" });
//   const out = pdf.create();
//   out.copyPages(a, [0, 2]);
//   out.copyPages(b, [...Array(b.pageCount).keys()]);
//   const font = out.embedStandardFont("Helvetica-Bold");
//   out.drawText(0, "DRAFT", { x: 72, y: 72, size: 48, font, color: [1, 0, 0], opacity: 0.3, rotate: 45 });
//   const bytes = out.save();                    // Uint8Array
//   const locked = out.save({ encrypt: { userPassword: "pw" } });
//   a.close(); b.close(); out.close();
//
// Documents live inside the module: close them when done. Bytes go in
// with one copy (straight from a Blob's stream with `openBlob`, no
// intermediate buffer) and the module takes them over as the document's
// source without copying again; saved bytes come out with one copy
// (`save`), or straight into a Blob (`saveBlob`).
//
// Positions and sizes are PDF points, y up, as in pdf-lib: text and
// images are anchored at their bottom-left corner (the baseline start for
// text) and turned `rotate` degrees counter-clockwise about it. Colors
// are [r, g, b] with components 0 to 1.
//
// Two builds share this file: pdf-core.wasm (load, save, page operations,
// drawing, metadata, encryption) and pdf.wasm (all of that, plus page text
// with positions, redaction, scrubbing and compression). `loadPdf()` loads
// the core, `loadPdf({ full: true })` the full build, each once. On the
// core, the four content methods throw a PdfError with code "needs-full".
// A document belongs to the module that opened it: to carry one over,
// `full.open(doc.save())`.
//
// A call that traps (out of memory) leaves the module broken, so it is
// replaced by a fresh instance: that call throws, the documents open at
// the time are lost (using them throws), and new ones work as before.

export const STANDARD_FONTS = [
  "Helvetica", "Helvetica-Bold", "Helvetica-Oblique", "Helvetica-BoldOblique",
  "Times-Roman", "Times-Bold", "Times-Italic", "Times-BoldItalic",
  "Courier", "Courier-Bold", "Courier-Oblique", "Courier-BoldOblique",
  "Symbol", "ZapfDingbats",
];

export const BLEND_MODES = [
  "Normal", "Multiply", "Screen", "Overlay", "Darken", "Lighten",
  "ColorDodge", "ColorBurn", "HardLight", "SoftLight", "Difference", "Exclusion",
];

const ERRORS = {
  "-1": "not-pdf", "-2": "password", "-3": "unsupported", "-4": "damaged",
  "-5": "no-page", "-6": "bad-handle", "-7": "font", "-8": "image",
};

const LINE_CAPS = { butt: 0, round: 1, square: 2, projecting: 2 };

/** An error from the module; `code` is one of not-pdf, password, unsupported, damaged, no-page, bad-handle, font, image, lost, needs-full. */
export class PdfError extends Error {
  constructor(message, code) {
    super(message);
    this.name = "PdfError";
    this.code = code;
  }
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** The two builds' file names: `loadPdf()` loads `core`, `loadPdf({ full: true })` `full`. */
export const BUILDS = { core: "pdf-core.wasm", full: "pdf.wasm" };

const loaded = new Map();

/**
 * The module, loaded once per build and shared: the core build by default,
 * the full one with `{ full: true }`. `base` is the URL of the folder the
 * .wasm files are in (default: this file's); `read(name)`, if given,
 * returns what to load instead (a URL, Response, ArrayBuffer or Uint8Array,
 * or a promise of one), e.g. `(name) => readFileSync(dir + name)` in node.
 * A failed load is not cached.
 */
export function loadPdf({ full = false, base = new URL(".", import.meta.url), read = null } = {}) {
  const name = full ? BUILDS.full : BUILDS.core;
  const key = `${read ? "read:" : String(base)}${name}`;
  let module = loaded.get(key);
  if (!module) {
    module = (async () => PdfModule.load(read ? await read(name) : new URL(name, base)))();
    loaded.set(key, module);
    module.catch(() => loaded.delete(key));
  }
  return module;
}

export class PdfModule {
  /** `source` is a URL, a Response, an ArrayBuffer, or a Uint8Array of `pdf.wasm` or `pdf-core.wasm`. */
  static async load(source) {
    let bytes;
    if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
      bytes = source;
    } else {
      const response = source instanceof Response ? source : await fetch(source);
      if (!response.ok) throw new Error(`could not load pdf.wasm: ${response.status} ${response.statusText}`);
      bytes = await response.arrayBuffer();
    }
    const { module, instance } = await WebAssembly.instantiate(bytes, {});
    return new PdfModule(instance, module);
  }

  constructor(instance, module) {
    this.exports = instance.exports;
    this.module = module;
    this.generation = 0;
  }

  /** Whether this is the full build (page text, redaction, scrubbing, compression). */
  get full() {
    return typeof this.exports.page_text === "function";
  }

  /** Throws unless this is the full build. */
  needFull(what) {
    if (!this.full) throw new PdfError(`${what} needs the full build of the pdf module (pdf.wasm: loadPdf({ full: true }))`, "needs-full");
  }

  /** The module's version, e.g. "0.1.0". */
  get version() {
    const e = this.exports;
    return decoder.decode(this.view(e.version_ptr(), e.version_len()));
  }

  view(ptr, len) {
    return new Uint8Array(this.exports.memory.buffer, ptr >>> 0, len >>> 0);
  }

  /** Runs `f`, replacing the instance if it traps, and turns error codes into PdfErrors. */
  call(f) {
    let result;
    try {
      result = f(this.exports);
    } catch (error) {
      this.exports = new WebAssembly.Instance(this.module, {}).exports;
      this.generation++;
      throw new PdfError(`the pdf module crashed (${error.message}) and was reloaded; open documents were lost`, "lost");
    }
    if (typeof result === "number" && result < 0 && result >= -8) {
      const e = this.exports;
      throw new PdfError(decoder.decode(this.view(e.error_ptr(), e.error_len())), ERRORS[result]);
    }
    return result;
  }

  /** Writes byte arrays one after another into the input buffer; returns their lengths. */
  input(...parts) {
    const total = parts.reduce((n, p) => n + p.length, 0);
    const ptr = this.call((e) => e.input(total)) >>> 0;
    let at = ptr;
    for (const p of parts) {
      new Uint8Array(this.exports.memory.buffer, at, p.length).set(p);
      at += p.length;
    }
    return parts.map((p) => p.length);
  }

  /** Writes a string into the input buffer as UTF-8; returns its length. */
  text(value) {
    const s = String(value);
    const ptr = this.call((e) => e.input(s.length * 3)) >>> 0;
    return encoder.encodeInto(s, new Uint8Array(this.exports.memory.buffer, ptr, s.length * 3)).written;
  }

  output(len) {
    return this.view(this.exports.output_ptr(), len);
  }

  /** Opens a PDF from bytes (Uint8Array or ArrayBuffer). Options: `password`. */
  open(bytes, options = {}) {
    const data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    const password = encoder.encode(options.password ?? "");
    const [len, pwLen] = this.input(data, password);
    const handle = this.call((e) => e.open_document(len, pwLen));
    return new PdfDocument(this, handle);
  }

  /** Opens a PDF from a Blob or File, streaming it straight into the module's memory. */
  async openBlob(blob, options = {}) {
    const password = encoder.encode(options.password ?? "");
    const size = blob.size;
    const ptr = this.call((e) => e.input(size + password.length)) >>> 0;
    const reader = blob.stream().getReader();
    let at = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      // Nothing calls into the module meanwhile, so memory cannot move.
      new Uint8Array(this.exports.memory.buffer, ptr + at, value.length).set(value);
      at += value.length;
    }
    if (at !== size) throw new PdfError(`read ${at} of ${size} bytes`, "damaged");
    new Uint8Array(this.exports.memory.buffer, ptr + size, password.length).set(password);
    const handle = this.call((e) => e.open_document(size, password.length));
    return new PdfDocument(this, handle);
  }

  /** A new, empty document. */
  create() {
    return new PdfDocument(this, this.call((e) => e.create_document()));
  }
}

const box = (a, k) => ({ x: a[k], y: a[k + 1], width: a[k + 2] - a[k], height: a[k + 3] - a[k + 1] });

function rgb(color, fallback) {
  if (color == null) return fallback;
  if (Array.isArray(color)) return color;
  if (typeof color === "object" && "r" in color) return [color.r, color.g, color.b];
  if (typeof color === "object" && "red" in color) return [color.red, color.green, color.blue];
  throw new TypeError("a color is [r, g, b] with components 0 to 1");
}

const NONE = [-1, 0, 0];

function blendIndex(mode) {
  if (mode == null) return 0;
  const i = BLEND_MODES.indexOf(mode);
  if (i < 0) throw new RangeError(`unknown blend mode ${mode}`);
  return i;
}

function capIndex(cap) {
  if (cap == null) return -1;
  if (typeof cap === "number") return cap;
  const v = LINE_CAPS[String(cap).toLowerCase()];
  if (v === undefined) throw new RangeError(`unknown line cap ${cap}`);
  return v;
}

/** A font of a document: measure text with it, draw with `drawText`. */
export class PdfFont {
  constructor(doc, id, name) {
    this.doc = doc;
    this.id = id;
    this.name = name;
  }

  /** The width of `text` at `size` points (no kerning: what is drawn). */
  widthOfTextAtSize(text, size) {
    const d = this.doc;
    return d.pdf.call((e) => e.text_width(d.handle(), this.id, d.pdf.text(text), size));
  }

  /** Ascender to descender at `size`, or the ascender alone with `{ descender: false }` (pdf-lib's heightAtSize). */
  heightAtSize(size, options = {}) {
    const d = this.doc;
    return d.pdf.call((e) => e.font_height(d.handle(), this.id, size, options.descender === false ? 0 : 1));
  }

  /** The size at which the font's full height is `height`. */
  sizeAtHeight(height) {
    return height / this.heightAtSize(1);
  }
}

/** An image of a document: draw with `drawImage`. */
export class PdfImage {
  constructor(doc, id, width, height) {
    this.doc = doc;
    this.id = id;
    this.width = width;
    this.height = height;
  }

  scale(factor) {
    return { width: this.width * factor, height: this.height * factor };
  }
}

export class PdfDocument {
  constructor(pdf, handle) {
    this.pdf = pdf;
    this.id = handle;
    this.generation = pdf.generation;
    this.described = null;
  }

  handle() {
    if (this.id === 0) throw new PdfError("the document is closed", "bad-handle");
    if (this.generation !== this.pdf.generation) throw new PdfError("the document was lost when the module crashed", "lost");
    return this.id;
  }

  run(f) {
    const h = this.handle();
    this.described = null;
    return this.pdf.call((e) => f(e, h));
  }

  /** Pages, information, encryption and metadata presence, read once until the next change. */
  describe() {
    if (!this.described) {
      const h = this.handle();
      const len = this.pdf.call((e) => e.describe(h));
      const raw = JSON.parse(decoder.decode(this.pdf.output(len)));
      raw.pages = raw.pages.map((a) => ({ mediaBox: box(a, 0), cropBox: box(a, 4), rotation: a[8] }));
      this.described = raw;
    }
    return this.described;
  }

  get pageCount() {
    const h = this.handle();
    return this.pdf.call((e) => e.page_count(h));
  }

  /** `{ mediaBox, cropBox, rotation }` of page `index` (boxes are `{x, y, width, height}`; the crop box is the media box when there is none). */
  page(index) {
    const p = this.describe().pages[index];
    if (!p) throw new PdfError(`there is no page ${index + 1}`, "no-page");
    return p;
  }

  pages() {
    return this.describe().pages;
  }

  /** The encryption the file was opened through (`{method, revision, bits, owner, permissions}`), or null. */
  get security() {
    return this.describe().security;
  }

  get encrypted() {
    return this.security !== null;
  }

  // ---- pages ---------------------------------------------------------------

  /** Sets a page's /Rotate (a multiple of 90, normalised to 0..270). */
  setRotation(index, degrees) {
    this.run((e, h) => e.set_rotation(h, index, Math.round(degrees)));
  }

  setMediaBox(index, x, y, width, height) {
    this.run((e, h) => e.set_box(h, index, 0, x, y, x + width, y + height));
  }

  setCropBox(index, x, y, width, height) {
    this.run((e, h) => e.set_box(h, index, 1, x, y, x + width, y + height));
  }

  removePage(index) {
    this.run((e, h) => e.remove_page(h, index));
  }

  movePage(from, to) {
    this.run((e, h) => e.move_page(h, from, to));
  }

  /** Keeps the pages listed, in that order (a page listed twice is duplicated). */
  reorder(indexes) {
    const list = new Uint8Array(new Uint32Array(indexes).buffer);
    this.pdf.input(list);
    this.run((e, h) => e.reorder(h, indexes.length));
  }

  /** Inserts a blank page of [width, height] points (US Letter by default) at `at`; returns its index. */
  insertPage(at, size = [612, 792]) {
    return this.run((e, h) => e.insert_page(h, at, size[0], size[1]));
  }

  /** Appends a blank page; returns its index. */
  addPage(size = [612, 792]) {
    return this.insertPage(this.pageCount, size);
  }

  /**
   * Copies pages of `source` (another document, or this one to duplicate)
   * into this document at `at` (the end by default). Fonts, images and
   * other objects they share are copied once, across calls too. Returns
   * the new pages' indexes.
   */
  copyPages(source, indexes, at = this.pageCount) {
    if (source.pdf !== this.pdf) throw new PdfError("copyPages: both documents must be open in the same module", "bad-handle");
    if (!indexes.length) return [];
    const list = new Uint8Array(new Uint32Array(indexes).buffer);
    this.pdf.input(list);
    const src = source.handle();
    const first = this.run((e, h) => e.copy_pages(h, src, indexes.length, at));
    source.described = null;
    return indexes.map((_, k) => first + k);
  }

  /**
   * After `copyPages`: brings `source`'s bookmarks that lead to a copied
   * page (and their parents), pointing at the copies. With `under` (a
   * file's name, say) they go under one bookmark of that name, which is
   * there even when the source has none. Returns how many were added.
   */
  copyBookmarks(source, { under = null } = {}) {
    if (source.pdf !== this.pdf) throw new PdfError("copyBookmarks: both documents must be open in the same module", "bad-handle");
    const src = source.handle();
    const len = under == null ? -1 : this.pdf.text(under);
    return this.run((e, h) => e.copy_bookmarks(h, src, len));
  }

  /**
   * What came along with the pages copied into this document so far:
   * `{ fields, renamed: [[old, new]], bookmarks, signatures, calculations,
   * scripts }`: form fields, those given a new name as another document's
   * had theirs, bookmarks, signatures (now only pictures of themselves),
   * calculations dropped with a renaming, and whether a source had scripts
   * of its own that its fields may rely on (never copied).
   */
  carried() {
    return this.json((e, h) => e.carried(h));
  }

  /**
   * What the document has outside its pages: `{ bookmarks, fields,
   * attachments, signatures, scripts, xfa }` (counts; `fields` shown on a
   * page, `signatures` with a value; `scripts` and `xfa` true or false).
   */
  extras() {
    return this.json((e, h) => e.extras(h));
  }

  /** Runs a call whose output is JSON. */
  json(f) {
    const len = this.run(f);
    return JSON.parse(decoder.decode(this.pdf.output(len)));
  }

  duplicatePage(index, at = index + 1) {
    return this.run((e, h) => e.duplicate_page(h, index, at));
  }

  // ---- fonts and images ------------------------------------------------------

  /** One of the 14 standard fonts by name (STANDARD_FONTS). */
  embedStandardFont(name) {
    const which = STANDARD_FONTS.indexOf(name);
    if (which < 0) throw new RangeError(`unknown standard font ${name}`);
    return new PdfFont(this, this.run((e, h) => e.standard_font(h, which)), name);
  }

  /** A TrueType or OpenType font (bytes of a .ttf, .otf or .ttc), subset to the glyphs drawn when saved. */
  embedFont(bytes, options = {}) {
    const [len] = this.pdf.input(bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes));
    return new PdfFont(this, this.run((e, h) => e.embed_font(h, len, options.face ?? 0)), null);
  }

  /** A JPEG (embedded as it is) or PNG (alpha becomes a soft mask). */
  embedImage(bytes) {
    const [len] = this.pdf.input(bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes));
    const id = this.run((e, h) => e.embed_image(h, len));
    const h = this.handle();
    const width = this.pdf.call((e) => e.image_width(h, id));
    const height = this.pdf.call((e) => e.image_height(h, id));
    return new PdfImage(this, id, width, height);
  }

  embedPng(bytes) {
    return this.embedImage(bytes);
  }

  embedJpg(bytes) {
    return this.embedImage(bytes);
  }

  // ---- drawing -----------------------------------------------------------------

  /** One line of text: `{ x, y, size, font, color, opacity, rotate }`; its baseline starts at (x, y). */
  drawText(index, text, o) {
    if (!(o.font instanceof PdfFont) || o.font.doc !== this) throw new TypeError("font: a PdfFont of this document");
    const [r, g, b] = rgb(o.color, [0, 0, 0]);
    const len = this.pdf.text(text);
    this.run((e, h) => e.draw_text(h, index, o.font.id, len, o.size ?? 24, o.x ?? 0, o.y ?? 0, o.rotate ?? 0, r, g, b, o.opacity ?? 1));
  }

  /** `{ x, y, width, height, rotate, opacity }`: the image's bottom-left corner at (x, y), turned about it. */
  drawImage(index, image, o = {}) {
    if (!(image instanceof PdfImage) || image.doc !== this) throw new TypeError("image: a PdfImage of this document");
    this.run((e, h) => e.draw_image(h, index, image.id, o.x ?? 0, o.y ?? 0, o.width ?? image.width, o.height ?? image.height, o.rotate ?? 0, o.opacity ?? 1));
  }

  shape(index, kind, x, y, a, b, o) {
    const fill = rgb(o.color, NONE);
    const stroke = rgb(o.borderColor, o.borderWidth && !o.color ? [0, 0, 0] : NONE);
    this.run((e, h) => e.draw_shape(h, index, kind, x, y, a, b, o.rotate ?? 0, ...fill, ...stroke,
      o.borderWidth ?? 0, capIndex(o.borderLineCap), o.opacity ?? 1, o.borderOpacity ?? o.opacity ?? 1, blendIndex(o.blendMode)));
  }

  /** `{ x, y, width, height, rotate, color, borderColor, borderWidth, borderLineCap, opacity, borderOpacity, blendMode }`. */
  drawRectangle(index, o) {
    this.shape(index, 0, o.x ?? 0, o.y ?? 0, o.width ?? 150, o.height ?? 100, o);
  }

  /** An ellipse centred on (x, y) with radii xScale and yScale; other options as drawRectangle. */
  drawEllipse(index, o) {
    this.shape(index, 1, o.x ?? 0, o.y ?? 0, o.xScale ?? 100, o.yScale ?? 100, o);
  }

  drawCircle(index, o) {
    this.shape(index, 1, o.x ?? 0, o.y ?? 0, o.size ?? 100, o.size ?? 100, o);
  }

  /** An SVG path, its origin at (x, y), y down as in SVG: `{ x, y, scale, rotate, color, borderColor, borderWidth, borderLineCap, opacity, borderOpacity, blendMode }`. */
  drawSvgPath(index, d, o = {}) {
    const fill = rgb(o.color, NONE);
    const stroke = rgb(o.borderColor, o.color ? NONE : [0, 0, 0]);
    const len = this.pdf.text(d);
    this.run((e, h) => e.draw_svg_path(h, index, len, o.x ?? 0, o.y ?? 0, o.scale ?? 1, o.rotate ?? 0, ...fill, ...stroke,
      o.borderWidth ?? 1, capIndex(o.borderLineCap), o.opacity ?? 1, o.borderOpacity ?? o.opacity ?? 1, blendIndex(o.blendMode)));
  }

  /** `{ start: {x, y}, end: {x, y}, thickness, color, opacity, lineCap }`. */
  drawLine(index, o) {
    const [r, g, b] = rgb(o.color, [0, 0, 0]);
    this.run((e, h) => e.draw_line(h, index, o.start.x, o.start.y, o.end.x, o.end.y, r, g, b, o.thickness ?? 1, capIndex(o.lineCap), o.opacity ?? 1));
  }

  // ---- metadata ------------------------------------------------------------------

  /** The information dictionary as text (dates stay in PDF form, `D:YYYYMMDDHHmmSS...`). */
  getInfo() {
    return { ...this.describe().info };
  }

  /** Sets an information entry (Title, Author, Subject, Keywords, Creator, Producer, CreationDate, ModDate, Trapped, or a custom key); null or "" removes it. A Date becomes a PDF date. */
  setInfo(key, value) {
    const k = encoder.encode(key);
    if (value == null || value === "") {
      this.pdf.input(k);
      this.run((e, h) => e.set_info(h, k.length, -1));
      return;
    }
    const v = encoder.encode(value instanceof Date ? pdfDate(value) : String(value));
    this.pdf.input(k, v);
    this.run((e, h) => e.set_info(h, k.length, v.length));
  }

  /** Removes the whole information dictionary. */
  removeInfo() {
    this.run((e, h) => e.remove_info(h));
  }

  /** Whether the catalog has an XMP metadata stream. */
  get hasXmp() {
    return this.describe().xmp;
  }

  /** The XMP packet as text, or null. */
  getXmp() {
    const h = this.handle();
    const len = this.pdf.call((e) => e.xmp(h));
    if (len === -9) return null;
    return decoder.decode(this.pdf.output(len));
  }

  /** Sets the XMP packet (text or bytes); null removes it, and the old stream is dropped on save. */
  setXmp(packet) {
    if (packet == null) {
      this.run((e, h) => e.set_xmp(h, -1));
      return;
    }
    const [len] = this.pdf.input(typeof packet === "string" ? encoder.encode(packet) : packet);
    this.run((e, h) => e.set_xmp(h, len));
  }

  // ---- content: text, redaction, compression (the full build only) ----------------

  /**
   * Page `index`'s text with each glyph's position: `{ text, count, quads,
   * starts, lengths, invisible }`. Glyph `k` is `text.slice(starts[k],
   * starts[k] + lengths[k])` (it may be empty: a glyph with no known
   * text); its box is the quad `quads[8k .. 8k+8]` (baseline start,
   * baseline end, top end, top start; x then y; PDF points in default user
   * space, y up). `text` also has the spaces and line breaks the gaps
   * between glyphs call for, which belong to no glyph.
   */
  pageText(index) {
    this.pdf.needFull("pageText");
    const len = this.run((e, h) => e.page_text(h, index));
    const out = this.pdf.output(len);
    const view = new DataView(out.buffer, out.byteOffset, out.byteLength);
    const count = view.getUint32(0, true);
    const textLen = view.getUint32(4, true);
    const quads = new Float32Array(count * 8);
    const starts = new Uint32Array(count);
    const lengths = new Uint32Array(count);
    const invisible = new Uint8Array(count);
    let at = 8;
    for (let k = 0; k < count; k++) {
      for (let j = 0; j < 8; j++) quads[k * 8 + j] = view.getFloat32(at + j * 4, true);
      starts[k] = view.getUint32(at + 32, true);
      lengths[k] = view.getUint32(at + 36, true);
      invisible[k] = view.getUint32(at + 40, true) & 1;
      at += 44;
    }
    const text = decoder.decode(out.subarray(at, at + textLen));
    return { text, count, quads, starts, lengths, invisible };
  }

  /**
   * Every occurrence of `term` on page `index`, case and white space
   * ignored (a name broken across lines is found): `[{ glyphs: [k...],
   * boxes: [{ x, y, width, height }] }]`, the boxes in default user space
   * (one per line the match is on, one per glyph for turned text), grown
   * by `pad` points (default 0.5). Pass a `pageText` result as `text` to
   * search one page for several terms.
   */
  findText(index, term, { pad = 0.5, text = null } = {}) {
    return findInText(text ?? this.pageText(index), term, pad);
  }

  /**
   * True redaction of page `index` under `boxes` (`[{ x, y, width, height }]`,
   * PDF points in default user space): text, image pixels, paths,
   * annotations and form XObject content under them are removed from the
   * file, the rest of the page stays as it was (text outside the boxes
   * stays text), and the boxes are painted. Options: `fill` ([r, g, b],
   * default black; null paints nothing), `paths` ("covered", the default:
   * remove paths inside a box and clip the rest; "touched": remove every
   * path a box meets), `images` ("pixels", the default: black out the
   * pixels under a box; "remove": remove whole images), `annotations`
   * (default true: remove those a box meets). Returns `{ glyphs, images,
   * paths, annotations, forms, flatten }`: `flatten` is null, or why the
   * page could not be redacted safely (an image the module cannot decode
   * under a box, a font whose metrics it does not know near one...), in
   * which case the page was not changed and should be flattened to an
   * image instead.
   */
  redactPage(index, boxes, options = {}) {
    this.pdf.needFull("redactPage");
    const rects = new Float64Array(boxes.length * 4);
    boxes.forEach((b, k) => rects.set([b.x, b.y, b.x + b.width, b.y + b.height], k * 4));
    this.pdf.input(new Uint8Array(rects.buffer));
    const fill = options.fill === null ? null : rgb(options.fill, [0, 0, 0]);
    const flags = (fill ? 0 : 1) | (options.paths === "touched" ? 2 : 0) | (options.images === "remove" ? 4 : 0) | (options.annotations === false ? 8 : 0);
    const [r, g, b] = fill ?? [0, 0, 0];
    const len = this.run((e, h) => e.redact_page(h, index, boxes.length, flags, r, g, b));
    return JSON.parse(decoder.decode(this.pdf.output(len)));
  }

  /**
   * Replaces every occurrence of the terms (case ignored) in the file's
   * text strings and XMP metadata: the document information, bookmarks,
   * form field values, annotation contents, alternate texts. Page content
   * is `redactPage`'s. Returns how many strings changed.
   */
  scrubText(terms, replacement = "") {
    this.pdf.needFull("scrubText");
    const list = encoder.encode(terms.map((t) => String(t).replace(/[\r\n]+/g, " ")).join("\n"));
    const rep = encoder.encode(replacement);
    this.pdf.input(list, rep);
    return this.run((e, h) => e.scrub_text(h, list.length, rep.length));
  }

  /**
   * Makes the document smaller in place without rasterising it (save it
   * afterwards): images resampled to `maxDpi` where the pages show them
   * above `threshold` (1.5; the presets use 1.2) times that, photographic ones stored as JPEG
   * at `jpegQuality` (1 to 100; null keeps every image lossless), flat
   * ones as Flate with PNG predictors; streams deflated again
   * (`recompressStreams`), duplicates merged (`mergeDuplicates`), unused
   * resources dropped (`dropUnused`), thumbnails and private data dropped
   * (`strip`): all default true. Or a preset name from COMPRESS_PRESETS.
   * Returns what it did: `{ images, imagesResampled, imagesToJpeg,
   * streams, duplicates, resourcesDropped, imageBytesBefore,
   * imageBytesAfter, streamBytesBefore, streamBytesAfter }`.
   */
  compress(options = {}) {
    this.pdf.needFull("compress");
    const o = typeof options === "string" ? COMPRESS_PRESETS[options] : options;
    if (!o) throw new RangeError(`unknown preset ${options}`);
    const flags = (o.recompressStreams === false ? 1 : 0) | (o.mergeDuplicates === false ? 2 : 0) | (o.dropUnused === false ? 4 : 0) | (o.strip === false ? 8 : 0);
    const len = this.run((e, h) => e.compress(h, o.jpegQuality ?? 0, o.maxDpi ?? 0, o.threshold ?? 1.5, flags));
    return JSON.parse(decoder.decode(this.pdf.output(len)));
  }

  // ---- forms (the full build only) --------------------------------------------------

  /**
   * The document's form: `{ fields, order, unplaced, xfa, signatures,
   * scripts }`. A field is `{ id, name, label, kind, readOnly, required,
   * multiline, password, comb, maxLength, editable, multiple, alwaysOne,
   * value, default, options: [{ value, label }], selected: [places], align
   * ("left", "center", "right"), size (points; 0 fits the box), format
   * (null or { kind, detail }), calculated, checked, widgets }`; `kind` is
   * "text", "checkbox", "radio", "dropdown", "list", "button" (nothing to
   * fill in) or "signature"; `format.kind` is "date", "time", "number",
   * "percent", "special" or "custom": what a script of the form would make
   * of the value (scripts are never run; `detail` is its arguments as
   * written, e.g. `"mm/dd/yyyy"`), `calculated` that a script works it out
   * and `checked` that one checks it. A widget is one place the field is
   * shown: `{ id, page, rect: { x, y, width, height }, rotation, state,
   * export, on, hidden, caption }` in the page's user space.
   *
   * `order` lists widget ids in the form's Tab order; `unplaced` counts
   * fields on no page; `xfa` is "none", "beside" (an XFA copy of the
   * fields, dropped at the first change) or "only" (an XFA form these
   * fields do not stand for); `signatures` counts signatures (a change
   * turns them into pictures of themselves).
   */
  form() {
    this.pdf.needFull("form");
    const form = this.json((e, h) => e.form(h));
    for (const f of form.fields) {
      f.options = f.options.map(([value, label]) => ({ value, label }));
      f.align = ["left", "center", "right"][f.align];
      f.format = f.format && { kind: f.format[0], detail: f.format[1] };
      for (const w of f.widgets) w.rect = box(w.rect, 0);
    }
    return form;
  }

  /**
   * Sets a field's value and draws it wherever the field is shown: text for
   * a text field (or a dropdown that takes text), `{ options: [places] }`
   * for a dropdown or list, `{ widget: id }` for a check box or radio
   * button (`{ widget: null }` turns the field off). Returns `{ missing,
   * clipped }`: characters no font at hand has (kept in the field, not
   * drawn), and whether the text is longer than its box.
   */
  setField(id, value) {
    this.pdf.needFull("setField");
    if (typeof value === "string") {
      const len = this.pdf.text(value);
      return this.json((e, h) => e.set_field_text(h, id, len));
    }
    if (value && "options" in value) {
      this.pdf.input(new Uint8Array(new Uint32Array(value.options).buffer));
      return this.json((e, h) => e.set_field_choice(h, id, value.options.length));
    }
    if (value && "widget" in value) {
      this.run((e, h) => e.set_field_button(h, id, value.widget ?? 0));
      return { missing: "", clipped: false };
    }
    throw new TypeError("setField: text, { options } or { widget }");
  }

  /** Fonts (`embedFont`) for characters neither the form's own fonts nor the standard ones have, tried in order. */
  setFormFonts(fonts) {
    this.pdf.needFull("setFormFonts");
    this.pdf.input(new Uint8Array(new Uint32Array(fonts.map((f) => f.id)).buffer));
    this.run((e, h) => e.set_form_fonts(h, fonts.length));
  }

  /** Draws the fields a form leaves to its viewer to draw, without changing a value (the first `setField` does it too). */
  drawFields() {
    this.pdf.needFull("drawFields");
    return this.json((e, h) => e.draw_fields(h));
  }

  /** Turns every field into page content as it looks now; no form is left. Returns how many fields there were. */
  flattenForm() {
    this.pdf.needFull("flattenForm");
    return this.run((e, h) => e.flatten_form(h));
  }

  /**
   * The transform from page `index`'s default user space to the page as
   * shown (crop box, its /Rotate plus `extraRotation` degrees clockwise),
   * top-left origin, y down, in points: `{ matrix: [a, b, c, d, e, f],
   * width, height }`. Fractions of the shown page are `x / width`, `y /
   * height`.
   */
  viewTransform(index, extraRotation = 0) {
    return viewTransform(this.page(index), extraRotation);
  }

  // ---- saving ----------------------------------------------------------------------

  saveView(options = {}) {
    const flags = (options.objectStreams === false ? 0 : 1) | (options.compress === false ? 0 : 2) | (options.encrypt ? 4 : 0);
    let userLen = 0, ownerLen = 0, permissions = -4;
    if (options.encrypt) {
      const enc = options.encrypt;
      const user = encoder.encode(enc.userPassword ?? "");
      const owner = encoder.encode(enc.ownerPassword ?? enc.userPassword ?? "");
      const seed = enc.seed ?? crypto.getRandomValues(new Uint8Array(32));
      [userLen, ownerLen] = this.pdf.input(user, owner, seed);
      permissions = permissionBits(enc.permissions);
    }
    const len = this.run((e, h) => e.save(h, flags, userLen, ownerLen, permissions));
    return this.pdf.output(len);
  }

  /**
   * The document as PDF bytes. Options: `objectStreams` (default true; false
   * writes a classic cross-reference table), `compress` (default true:
   * deflate streams stored without a filter), `encrypt` ({ userPassword,
   * ownerPassword (defaults to the user's), permissions: { print, modify,
   * copy, annotate, fillForms, accessibility, assemble, printHighQuality }
   * (each default true) }: AES-256).
   */
  save(options = {}) {
    return this.saveView(options).slice();
  }

  /** As `save`, straight into a Blob. */
  saveBlob(options = {}) {
    return new Blob([this.saveView(options)], { type: "application/pdf" });
  }

  /** Frees the document. */
  close() {
    if (this.id !== 0 && this.generation === this.pdf.generation) this.pdf.call((e) => e.close_document(this.id));
    this.id = 0;
  }
}

/** Compression presets for `compress`: the old rasterising compressor's levels, and lossless. */
export const COMPRESS_PRESETS = {
  lossless: { jpegQuality: null, maxDpi: null },
  light: { jpegQuality: 82, maxDpi: 150, threshold: 1.2 },
  balanced: { jpegQuality: 68, maxDpi: 120, threshold: 1.2 },
  strong: { jpegQuality: 50, maxDpi: 96, threshold: 1.2 },
};

/** `pageText`'s glyph boxes as `{ x, y, width, height }` bounds, one per glyph listed (default user space). */
export function glyphBounds(text, k) {
  const q = text.quads;
  const xs = [q[k * 8], q[k * 8 + 2], q[k * 8 + 4], q[k * 8 + 6]];
  const ys = [q[k * 8 + 1], q[k * 8 + 3], q[k * 8 + 5], q[k * 8 + 7]];
  const x = Math.min(...xs), y = Math.min(...ys);
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y };
}

/** Matches of `term` in a `pageText` result (see PdfDocument.findText). */
export function findInText(text, term, pad = 0.5) {
  const wanted = [...String(term).toLowerCase()].filter((c) => !/\s/.test(c)).join("");
  if (!wanted) return [];
  let chars = "";
  const owner = [];
  for (let k = 0; k < text.count; k++) {
    const piece = text.text.slice(text.starts[k], text.starts[k] + text.lengths[k]).toLowerCase();
    for (const c of piece) {
      if (/\s/.test(c)) continue;
      chars += c;
      for (let u = 0; u < c.length; u++) owner.push(k);
    }
  }
  const out = [];
  let from = 0;
  for (;;) {
    const at = chars.indexOf(wanted, from);
    if (at < 0) break;
    const glyphs = [...new Set(owner.slice(at, at + wanted.length))];
    out.push({ glyphs, boxes: lineBoxes(text, glyphs, pad) });
    from = at + wanted.length;
  }
  return out;
}

/** Boxes over glyphs: one per run on the same upright line, one per glyph otherwise. */
export function lineBoxes(text, glyphs, pad = 0.5) {
  const out = [];
  let lastY = null;
  for (const k of glyphs) {
    const q = text.quads;
    const b = glyphBounds(text, k);
    const box = { x: b.x - pad, y: b.y - pad, width: b.width + 2 * pad, height: b.height + 2 * pad };
    const upright = Math.abs(q[k * 8 + 1] - q[k * 8 + 3]) < 1e-3;
    const prev = out[out.length - 1];
    if (prev && upright && lastY !== null && Math.abs(q[k * 8 + 1] - lastY) < 1e-3 && box.x <= prev.x + prev.width + box.height) {
      const x0 = Math.min(prev.x, box.x), y0 = Math.min(prev.y, box.y);
      const x1 = Math.max(prev.x + prev.width, box.x + box.width), y1 = Math.max(prev.y + prev.height, box.y + box.height);
      Object.assign(prev, { x: x0, y: y0, width: x1 - x0, height: y1 - y0 });
    } else {
      out.push(box);
    }
    lastY = upright ? q[k * 8 + 1] : null;
  }
  return out;
}

/** See PdfDocument.viewTransform; `page` is a `page(i)` result. */
export function viewTransform(page, extraRotation = 0) {
  const c = page.cropBox;
  const x0 = c.x, y0 = c.y, x1 = c.x + c.width, y1 = c.y + c.height;
  const rotation = ((((page.rotation + extraRotation) % 360) + 360) % 360);
  switch (rotation) {
    case 90: return { matrix: [0, 1, 1, 0, -y0, -x0], width: c.height, height: c.width };
    case 180: return { matrix: [-1, 0, 0, 1, x1, -y0], width: c.width, height: c.height };
    case 270: return { matrix: [0, -1, -1, 0, y1, x1], width: c.height, height: c.width };
    default: return { matrix: [1, 0, 0, -1, -x0, y1], width: c.width, height: c.height };
  }
}

/** The /P value for a set of permissions (absent ones granted). */
export function permissionBits(p = {}) {
  let bits = 0xfffff0c0;
  const on = (key) => p[key] !== false;
  [["print", 3], ["modify", 4], ["copy", 5], ["annotate", 6], ["fillForms", 9], ["accessibility", 10], ["assemble", 11], ["printHighQuality", 12]]
    .forEach(([key, bit]) => { if (on(key)) bits |= 1 << (bit - 1); });
  return bits | 0;
}

/** A Date as a PDF date string (UTC). */
export function pdfDate(date) {
  const p = (n, w = 2) => String(n).padStart(w, "0");
  return `D:${p(date.getUTCFullYear(), 4)}${p(date.getUTCMonth() + 1)}${p(date.getUTCDate())}${p(date.getUTCHours())}${p(date.getUTCMinutes())}${p(date.getUTCSeconds())}Z`;
}

/** A PDF date string (`D:YYYYMMDDHHmmSSOHH'mm`) as a Date, or null. */
export function parsePdfDate(text) {
  const m = /^(?:D:)?(\d{4})(\d{2})?(\d{2})?(\d{2})?(\d{2})?(\d{2})?([Zz+-])?(\d{2})?'?(\d{2})?'?/.exec(String(text ?? "").trim());
  if (!m) return null;
  const [, y, mo = "01", d = "01", h = "00", mi = "00", s = "00", sign, oh = "00", om = "00"] = m;
  let t = Date.UTC(+y, +mo - 1, +d, +h, +mi, +s);
  if (sign === "+" || sign === "-") t -= (sign === "+" ? 1 : -1) * (+oh * 60 + +om) * 60000;
  const date = new Date(t);
  return Number.isNaN(date.getTime()) ? null : date;
}
