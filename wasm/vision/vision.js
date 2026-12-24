// limetools vision: the JavaScript side of the module. No bundler and no
// dependencies; an ES module for a worker (a press takes a tenth of a
// second, a frame of video some milliseconds, so keep it off the page's
// thread), or node.
//
//   import { Vision } from "./vision.js";
//   const vision = await Vision.load(new URL("./vision.wasm", import.meta.url));
//
//   vision.loadPress(bytes);                      // a thing in a picture
//   vision.picture(imageData);
//   const { mask, side } = vision.press(0.5, 0.4); // side * side bytes
//
//   vision.loadPerson(bytes);                     // the people in a frame
//   const { mask, width, height } = vision.person(imageData);
//
//   vision.loadFaces({ near, far });              // faces, and points on one
//   vision.loadMesh(bytes);
//   for (const face of vision.faces(imageData)) {
//     const { points, score, next } = vision.mesh(imageData, face.square);
//   }
//
//   vision.loadText({ find, read });              // printed text on a page
//   const pieces = vision.text(imageData);
//   while (vision.textStep()) { /* one piece read: say how far it is */ }
//   const { sure, lines } = vision.textLines();
//
// Networks come from convert.mjs (those for text from convert-text.mjs), beside this file. Pixels are copied once a
// call into memory the module keeps; `null` instead of a picture means the
// pixels of the call before, so several networks can look at one frame.

const KIND = { press: 0, person: 1, near: 2, far: 3, mesh: 4, find: 5, read: 6 };
const POINTS = 478;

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
  #width = 0;
  #height = 0;

  constructor(instance) {
    this.#e = instance.exports;
  }

  /** The module's version, e.g. "0.3.0". */
  get version() {
    return this.#text(this.#e.version_ptr(), this.#e.version_len());
  }

  /** Bytes the module holds for its networks and pictures. */
  get bytes() {
    return this.#e.bytes() >>> 0;
  }

  // Each takes a network (a Uint8Array of a `.ltnet` file) and throws when it
  // is damaged or of another kind; there is none of that kind then.
  loadPress(file) { this.#load(KIND.press, file); }
  loadPerson(file) { this.#load(KIND.person, file); }
  loadMesh(file) { this.#load(KIND.mesh, file); }
  /** `near` finds large faces, turned ones too; `far` finds small ones. One or both. */
  loadFaces({ near, far }) {
    if (near) this.#load(KIND.near, near);
    if (far) this.#load(KIND.far, far);
  }

  /** The two networks for printed text, both at once. */
  loadText({ find, read }) {
    this.#load(KIND.find, find);
    this.#load(KIND.read, read);
  }

  /**
   * Takes the picture to press on: an `ImageData`, or its like. The network
   * sees it at 512 x 512, so a copy of about 1024 on the long side is plenty.
   */
  picture(image) {
    this.#pixels(image);
    this.#check(this.#e.press_picture(this.#width, this.#height));
  }

  /** The mask of the thing at (x, y), both in 0..1 of the picture's width and height. */
  press(x, y) {
    this.#check(this.#e.press(x, y));
    const mask = this.#mask();
    return { mask, side: Math.sqrt(mask.length) };
  }

  /**
   * The people in a picture: a mask of 256 x 144 bytes, the whole picture
   * squeezed to that shape. `into` (as many bytes) is filled and given back
   * instead of a new array.
   */
  person(image, into) {
    this.#pixels(image);
    this.#check(this.#e.person(this.#width, this.#height));
    return { mask: this.#mask(into), width: 256, height: 144 };
  }

  /**
   * The faces in a picture, best first, at most 16, in its pixels: `score`
   * (0..1, at least `least`), the box `x, y, width, height`, `points` (left
   * eye, right eye, nose tip, mouth, left ear, right ear, as the viewer sees
   * them), and the `square` to give to `mesh`.
   */
  faces(image, { least = 0.5 } = {}) {
    this.#pixels(image);
    const n = this.#check(this.#e.faces(this.#width, this.#height, least));
    const f = this.#floats();
    return Array.from({ length: n }, (_, i) => {
      const [score, cx, cy, width, height, ...p] = f.subarray(i * 17, i * 17 + 17);
      const points = Array.from({ length: 6 }, (_, k) => ({ x: p[2 * k], y: p[2 * k + 1] }));
      const [a, b] = points;
      const square = { x: cx, y: cy, side: 1.5 * Math.max(width, height), turn: Math.atan2(b.y - a.y, b.x - a.x) };
      return { score, x: cx - width / 2, y: cy - height / 2, width, height, points, square };
    });
  }

  /**
   * 478 points on the face in a square of the picture (its middle x and y,
   * side, and turn in radians): `points` holds x, y and z for each, in the
   * picture's pixels, less z being nearer; `score` says how sure it is that
   * there was a face (0..1); `next` is the square for the next frame. `into`
   * (478 * 3 floats) is filled instead of a new array.
   */
  mesh(image, square, into) {
    this.#pixels(image);
    this.#check(this.#e.mesh(this.#width, this.#height, square.x, square.y, square.side, square.turn));
    const f = this.#floats();
    const points = into ?? new Float32Array(POINTS * 3);
    points.set(f.subarray(5));
    return { points, score: f[0], next: { x: f[1], y: f[2], side: f[3], turn: f[4] } };
  }

  /**
   * Finds the printed text on a page (upright, about 1600 pixels or more on
   * the long side) and gives how many pieces there are. Then `textStep` reads
   * them one by one, and `textLines` gives what was read.
   */
  text(image) {
    this.#pixels(image);
    return this.#check(this.#e.text(this.#width, this.#height));
  }

  /** Reads the next piece; `false` when all are read. No other call on pictures may come between. */
  textStep() {
    return this.#check(this.#e.text_step(this.#width, this.#height)) === 1;
  }

  /**
   * What was read, in reading order: `lines` of `words`, each with its `text`
   * and its place in the picture's pixels: the middle `x`, `y`, `width`,
   * `height`, and `turn` (radians, clockwise). `apart`: more room above that
   * line than usual. `sure` (0..1) is for the whole page: about 0.98 on clear
   * print, below 0.85 on what this reader cannot read, another script or
   * handwriting too, for which it gives wrong letters all the same. Pieces less
   * sure than `least` are left out. `sideways`: the page lies on its side.
   */
  textLines({ least = 0.75 } = {}) {
    this.#check(this.#e.text_lines(least));
    const f = this.#floats();
    const words = new TextDecoder().decode(this.#mask()).split("\n");
    const lines = [];
    for (let i = 0; 2 + i * 8 < f.length; i++) {
      const [line, apart, sure, x, y, width, height, turn] = f.subarray(2 + i * 8, 10 + i * 8);
      if (line === lines.length) lines.push({ apart: apart === 1, words: [] });
      lines[line].words.push({ text: words[i], sure, x, y, width, height, turn });
    }
    return { sure: f[0], sideways: f[1] === 1, lines };
  }

  /** The letters the reader knows, beside the space. */
  get letters() {
    this.#e.text_letters();
    return new TextDecoder().decode(this.#mask());
  }

  #load(kind, file) {
    const at = this.#e.buffer(file.length) >>> 0;
    if (!at) throw new Error("out of memory");
    new Uint8Array(this.#e.memory.buffer).set(file, at);
    this.#check(this.#e.load(kind));
  }

  #pixels(image) {
    if (image === null && this.#width) return;
    const { data, width, height } = image;
    if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0 || data.length !== width * height * 4) {
      throw new RangeError("the pixels do not match the size given");
    }
    this.#width = 0;
    const at = this.#e.pixels(data.length) >>> 0;
    if (!at) throw new Error("out of memory");
    new Uint8Array(this.#e.memory.buffer).set(data, at);
    this.#width = width;
    this.#height = height;
  }

  /** The mask of the last call, copied out. */
  #mask(into) {
    const at = this.#e.mask_ptr() >>> 0;
    const mask = new Uint8Array(this.#e.memory.buffer, at, this.#e.mask_len() >>> 0);
    if (!into) return mask.slice();
    into.set(mask);
    return into;
  }

  /** The floats of the last call, where they are: gone with the next one. */
  #floats() {
    return new Float32Array(this.#e.memory.buffer, this.#e.floats_ptr() >>> 0, this.#e.floats_len() >>> 0);
  }

  #check(code) {
    if (code < 0) throw new Error(this.#text(this.#e.message_ptr(), this.#e.message_len()));
    return code;
  }

  #text(ptr, len) {
    return new TextDecoder().decode(new Uint8Array(this.#e.memory.buffer).slice(ptr >>> 0, (ptr >>> 0) + (len >>> 0)));
  }
}
