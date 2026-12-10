// limetools hash: the JavaScript side of the module's contract.
// No bundler and no dependencies; an ES module that works in a page, a
// worker, or node.
//
//   import { load } from "./hash.js";
//   const hash = await load(new URL("./hash.wasm", import.meta.url));
//
//   hash.hex(hash.digest("sha256", bytes));          // one-shot
//
//   const h = hash.create(["md5", "sha256"]);        // several algorithms,
//   for await (const chunk of file.stream()) h.update(chunk); // one pass
//   const { md5, sha256 } = h.digest();              // Uint8Arrays
//
// Zero-copy feeding: `h.input(n)` is a view of the module's own input
// buffer; write up to n bytes into it (`reader.read` into it, a
// `TextEncoder.encodeInto`, a WebGL readPixels...), then `h.commit(k)`
// hashes the first k. `update(data)` does the same with a copy, in slices
// of at most 4 MiB, so the module's memory stays small whatever the size.
//
// A call that traps (out of memory) leaves the module's state broken, so the
// instance is dropped and a fresh one made from the compiled module; that
// call throws, hashers made before it throw when used, and everything made
// after works as before.

export const ALGORITHMS = ["md5", "sha1", "sha224", "sha256", "sha384", "sha512", "crc32"];
export const DIGEST_LENGTHS = { md5: 16, sha1: 20, sha224: 28, sha256: 32, sha384: 48, sha512: 64, crc32: 4 };

/** The most bytes copied into the module at once. */
export const SLICE = 4 << 20;

/** `source` is a URL, a Response, an ArrayBuffer, or a Uint8Array of `hash.wasm`. */
export async function load(source) {
  return HashModule.load(source);
}

/** Lower-case hexadecimal of a digest. */
export function hex(bytes) {
  let s = "";
  for (let i = 0; i < bytes.length; i++) s += (bytes[i] < 16 ? "0" : "") + bytes[i].toString(16);
  return s;
}

function bitsOf(algorithms) {
  let bits = 0;
  for (const name of algorithms) {
    const i = ALGORITHMS.indexOf(String(name).toLowerCase().replace("-", ""));
    if (i < 0) throw new RangeError(`unknown hash algorithm ${name}`);
    bits |= 1 << i;
  }
  if (!bits) throw new RangeError("no hash algorithm given");
  return bits;
}

/** The digests written one after another, split per algorithm. */
function split(bytes, bits) {
  const out = {};
  let at = 0;
  ALGORITHMS.forEach((name, i) => {
    if (bits & (1 << i)) {
      out[name] = bytes.slice(at, at + DIGEST_LENGTHS[name]);
      at += DIGEST_LENGTHS[name];
    }
  });
  return out;
}

export class HashModule {
  /** `source` is a URL, a Response, an ArrayBuffer, or a Uint8Array of `hash.wasm`. */
  static async load(source) {
    let bytes;
    if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
      bytes = source;
    } else {
      const response = source instanceof Response ? source : await fetch(source);
      if (!response.ok) {
        throw new Error(`could not load hash.wasm: ${response.status} ${response.statusText}`);
      }
      bytes = await response.arrayBuffer();
    }
    const { module, instance } = await WebAssembly.instantiate(bytes, {});
    return new HashModule(instance, module);
  }

  constructor(instance, module) {
    this.exports = instance.exports;
    this.module = module;
    this.epoch = 0;
  }

  /** The module's version, e.g. "0.1.0". */
  get version() {
    const e = this.exports;
    const ptr = e.version_ptr() >>> 0;
    return new TextDecoder().decode(new Uint8Array(e.memory.buffer, ptr, e.version_len() >>> 0));
  }

  /** Lower-case hexadecimal of a digest. */
  hex(bytes) {
    return hex(bytes);
  }

  /**
   * A streaming hasher. `algorithms` is one name ("sha256"; "SHA-256" works
   * too) or a list; with a list, `digest()` returns `{ name: Uint8Array }`.
   */
  create(algorithms) {
    const list = typeof algorithms === "string" ? [algorithms] : algorithms;
    const bits = bitsOf(list);
    const handle = this.call(() => this.exports.create(bits)) >>> 0;
    return new Hasher(this, handle, bits, typeof algorithms === "string" ? ALGORITHMS[31 - Math.clz32(bits)] : null);
  }

  /** One-shot: the digest of `data` (a Uint8Array, ArrayBuffer or string, hashed as UTF-8). */
  digest(algorithm, data) {
    return this.digestAll(data, [algorithm])[ALGORITHMS[31 - Math.clz32(bitsOf([algorithm]))]];
  }

  /** One-shot, several algorithms in one pass: `{ name: Uint8Array }`. */
  digestAll(data, algorithms) {
    const bytes = toBytes(data);
    const bits = bitsOf(algorithms);
    if (bytes.length > SLICE) {
      const h = this.create(Array.from(algorithms));
      h.update(bytes);
      return h.digest();
    }
    const n = this.call(() => {
      const e = this.exports;
      const ptr = e.input(bytes.length) >>> 0; // may grow memory: read .buffer after
      new Uint8Array(e.memory.buffer, ptr, bytes.length).set(bytes);
      return e.digest(bits, bytes.length);
    });
    return split(this.output(n), bits);
  }

  /** The output buffer's first `n` bytes, copied out. */
  output(n) {
    const e = this.exports;
    const ptr = e.output_ptr() >>> 0;
    return new Uint8Array(e.memory.buffer, ptr, n).slice();
  }

  call(f) {
    try {
      return f();
    } catch (error) {
      if (!(error instanceof WebAssembly.RuntimeError)) throw error;
      // A trap: nothing more is called on this instance.
      this.exports = new WebAssembly.Instance(this.module, {}).exports;
      this.epoch++;
      throw new Error(`the hash module crashed (${error.message}) and was reloaded`);
    }
  }
}

function toBytes(data) {
  if (typeof data === "string") return new TextEncoder().encode(data);
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  throw new TypeError("expected a Uint8Array, an ArrayBuffer or a string");
}

class Hasher {
  constructor(mod, handle, bits, single) {
    this.mod = mod;
    this.handle = handle;
    this.bits = bits;
    this.single = single;
    this.epoch = mod.epoch;
  }

  #live() {
    if (!this.handle) throw new Error("this hasher is finished");
    if (this.epoch !== this.mod.epoch) throw new Error("this hasher was lost when the hash module reloaded");
    return this.mod.exports;
  }

  /** Hashes `data` (Uint8Array, ArrayBuffer, any typed array, or a string as UTF-8). */
  update(data) {
    const bytes = toBytes(data);
    for (let at = 0; at < bytes.length; at += SLICE) {
      const piece = bytes.subarray(at, at + SLICE);
      this.input(piece.length).set(piece);
      this.commit(piece.length);
    }
    return this;
  }

  /**
   * The module's input buffer, `length` bytes, to write data into before
   * `commit`. Valid until the next call into the module.
   */
  input(length) {
    const e = this.#live();
    const ptr = this.mod.call(() => e.input(length)) >>> 0;
    return new Uint8Array(this.mod.exports.memory.buffer, ptr, length);
  }

  /** Hashes the first `length` bytes written into `input()`. */
  commit(length) {
    const e = this.#live();
    if (this.mod.call(() => e.update(this.handle, length)) < 0) throw new RangeError("commit past the input buffer");
    return this;
  }

  /**
   * Finishes: a Uint8Array for a hasher made with one name, else
   * `{ name: Uint8Array }`. The hasher can't be used afterwards.
   */
  digest() {
    const e = this.#live();
    const n = this.mod.call(() => e.finish(this.handle));
    this.handle = 0;
    const out = split(this.mod.output(n), this.bits);
    return this.single ? out[this.single] : out;
  }

  /** Drops the hasher without finishing it. */
  free() {
    if (this.handle && this.epoch === this.mod.epoch) this.mod.exports.discard(this.handle);
    this.handle = 0;
  }
}
