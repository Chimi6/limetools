// limetools matte: background removal in the browser. The page's side of
// the module: no bundler, no dependencies; an ES module for a page or
// node. The work happens in workers (`matte-worker.js`, beside this file).
//
//   import { Matte } from "./matte.js";
//   const matte = await Matte.load(new URL("./matte-threads.wasm", import.meta.url));
//   await matte.loadModel(["isnet.matte.0", "isnet.matte.1"], { onProgress });
//   const { mask } = await matte.run(ctx.getImageData(0, 0, w, h), { onProgress, signal });
//   // mask: Uint8Array, one alpha byte per pixel, w * h
//
// Threads need shared memory, which a browser gives a page only when it is
// cross-origin isolated (COOP same-origin + COEP require-corp or
// credentialless). Where it is not, `load` falls back to `matte.wasm`
// (beside the URL given, or `options.fallback`), one thread, same API.

const PAGE = 65536;

/** Whether this engine can run the threaded module here. */
function canThread() {
  try {
    if (typeof SharedArrayBuffer === "undefined") return false;
    if (typeof crossOriginIsolated !== "undefined" && !crossOriginIsolated) return false;
    return new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer instanceof SharedArrayBuffer;
  } catch {
    return false;
  }
}

async function bytesOf(source) {
  if (source instanceof Uint8Array || source instanceof ArrayBuffer) return source;
  const response = source instanceof Response ? source : await fetch(source);
  if (!response.ok) throw new Error(`could not load ${source}: ${response.status} ${response.statusText}`);
  return response.arrayBuffer();
}

/** The memory import's limits, read from the module's import section. */
function memoryLimits(bytes) {
  const b = new Uint8Array(bytes instanceof ArrayBuffer ? bytes : bytes.buffer, bytes.byteOffset ?? 0);
  let p = 8;
  const leb = () => {
    let result = 0;
    let shift = 0;
    for (;;) {
      const byte = b[p++];
      result += (byte & 0x7f) * 2 ** shift;
      if (byte < 0x80) return result;
      shift += 7;
    }
  };
  const name = () => {
    const n = leb();
    const s = new TextDecoder().decode(b.subarray(p, p + n));
    p += n;
    return s;
  };
  while (p < b.length) {
    const id = b[p++];
    const size = leb();
    const end = p + size;
    if (id === 2) {
      for (let count = leb(); count > 0; count--) {
        name();
        name();
        const kind = b[p++];
        if (kind === 0) leb();
        else if (kind === 1) { p++; const f = b[p++]; leb(); if (f & 1) leb(); }
        else if (kind === 2) {
          const flags = b[p++];
          const initial = leb();
          const maximum = flags & 1 ? leb() : 65536;
          return { initial, maximum };
        } else if (kind === 3) p += 2;
        else throw new Error("unexpected import kind");
      }
    }
    p = end;
  }
  return null;
}

/** A shared memory as large (up to `maximumBytes`) as the engine grants. */
function sharedMemory(limits, maximumBytes) {
  let maximum = Math.min(limits.maximum, Math.max(limits.initial, Math.floor(maximumBytes / PAGE)));
  for (;;) {
    try {
      return new WebAssembly.Memory({ initial: limits.initial, maximum, shared: true });
    } catch (error) {
      if (maximum <= limits.initial || maximum <= 8192) throw error;
      maximum = Math.max(limits.initial, Math.floor(maximum / 2));
    }
  }
}

export class Matte {
  /** Whether the threaded module can run on this page (no download). */
  static supported() {
    return { threads: canThread(), wasm: typeof WebAssembly === "object" };
  }

  /**
   * Loads the module and starts its workers. `source` is the URL (or
   * Response, or bytes) of `matte-threads.wasm` or of `matte.wasm`.
   * Options:
   * - `threads`: threads to run on (default: the machine's cores, at most 8);
   *   1 loads the one-thread module.
   * - `fallback`: where `matte.wasm` is, when `source` is bytes or not beside it.
   * - `worker`: the URL of `matte-worker.js` (default: beside this file).
   * - `maximumMemory`: bytes the shared memory may grow to (default 2 GiB).
   * - `model`, `onProgress`: a model to load at once (as `loadModel`).
   */
  static async load(source, options = {}) {
    const m = new Matte();
    await m.#start(source, options);
    if (options.model) await m.loadModel(options.model, { onProgress: options.onProgress });
    return m;
  }

  #options = {};
  #source = null;
  #workers = [];
  #compute = null;
  #memory = null;
  #calls = new Map();
  #nextId = 1;
  #cancelPointer = 0;
  #modelSource = null;
  #broken = null;
  #Worker = null;
  threaded = false;
  threads = 1;
  module = "";
  version = "";

  async #start(source, options) {
    this.#options = options;
    this.#source = source;
    const isNode = typeof process !== "undefined" && !!process.versions?.node && typeof window === "undefined";
    if (isNode) this.#Worker = (await import(["node", "worker_threads"].join(":"))).Worker;
    const cores = (typeof navigator !== "undefined" && navigator.hardwareConcurrency) || 4;
    const wanted = Math.max(1, Math.min(64, options.threads ?? Math.min(cores, 8)));
    const workerUrl = options.worker ?? new URL("./matte-worker.js", import.meta.url);
    const isUrl = typeof source === "string" || source instanceof URL;
    const threadedName = isUrl && /matte-threads\.wasm(\?|#|$)/.test(String(source));
    let fallback = options.fallback ?? null;
    if (!fallback && isUrl) {
      const at = new URL(String(source), typeof location !== "undefined" ? location.href : undefined);
      fallback = threadedName ? new URL("matte.wasm", at) : at;
    }

    let bytes;
    let threaded = wanted > 1 && canThread();
    if (threaded) {
      bytes = await bytesOf(source);
      const limits = memoryLimits(bytes);
      if (!limits) threaded = false; // a one-thread module was given
      else {
        const compiled = await WebAssembly.compile(bytes);
        this.#memory = sharedMemory(limits, options.maximumMemory ?? 2 ** 31);
        const slots = wanted; // threads - 1 are used; one spare
        const controlBuffer = new SharedArrayBuffer(4 * (8 + 4 * slots));
        // The compute worker's instance first: the first instance on a
        // memory initialises it (data and the main thread's thread-locals),
        // and is the module's main thread.
        await this.#startCompute(workerUrl, { role: "compute", module: compiled, memory: this.#memory, controlBuffer, slots, threads: wanted });
        // Then the pool, all started before any run, since a thread that
        // is busy computing cannot wait for a browser to start a worker.
        const pool = [];
        for (let slot = 0; slot < slots; slot++) {
          const w = this.#spawn(workerUrl);
          pool.push(new Promise((resolve, reject) => {
            w.onMessage = (msg) => (msg.kind === "ready" ? resolve() : reject(new Error(msg.message)));
          }));
          w.post({ role: "pool", module: compiled, memory: this.#memory, controlBuffer, slots, slot });
        }
        await Promise.all(pool);
        this.threaded = true;
        this.threads = wanted;
        this.module = "matte-threads.wasm";
        for (const w of this.#workers) if (w !== this.#compute) w.onMessage = (msg) => msg.kind === "crashed" && this.#crash(msg.message);
        return;
      }
    }
    // One thread: the given module if it is the one-thread build, else the fallback.
    if (!bytes && !isUrl) bytes = await bytesOf(source);
    if (!bytes || memoryLimits(bytes)) {
      if (!fallback) throw new Error("threads are not available here and no fallback (matte.wasm) was given");
      bytes = await bytesOf(fallback);
    }
    const compiled = await WebAssembly.compile(bytes);
    await this.#startCompute(workerUrl, { role: "compute", module: compiled, threads: 1 });
    this.threaded = false;
    this.threads = 1;
    this.module = "matte.wasm";
  }

  #spawn(url) {
    const handle = { onMessage: () => {}, post: null, end: null };
    if (this.#Worker) {
      const w = new this.#Worker(url instanceof URL ? url : new URL(url));
      w.on("message", (m) => handle.onMessage(m));
      w.on("error", (e) => handle.onMessage({ kind: "crashed", message: e.message }));
      handle.post = (m, t) => w.postMessage(m, t);
      handle.end = () => w.terminate();
    } else {
      const w = new Worker(url);
      w.onmessage = (e) => handle.onMessage(e.data);
      w.onerror = (e) => handle.onMessage({ kind: "crashed", message: `${e.message ?? "the worker failed to start"} (${url}: is it served with the page's Cross-Origin-Embedder-Policy?)` });
      handle.post = (m, t) => w.postMessage(m, t);
      handle.end = () => w.terminate();
    }
    this.#workers.push(handle);
    return handle;
  }

  async #startCompute(url, first) {
    const w = this.#spawn(url);
    this.#compute = w;
    await new Promise((resolve, reject) => {
      w.onMessage = (msg) => {
        if (msg.kind === "ready") {
          this.version = msg.version;
          this.#cancelPointer = msg.cancelPointer;
          w.onMessage = (m) => this.#onMessage(m);
          resolve();
        } else if (msg.kind === "crashed") reject(new Error(msg.message));
      };
      w.post(first);
    });
  }

  #onMessage(msg) {
    if (msg.kind === "crashed") return this.#crash(msg.message);
    const call = this.#calls.get(msg.id);
    if (!call) return;
    if (msg.kind === "progress") return call.onProgress?.(msg);
    this.#calls.delete(msg.id);
    if (msg.kind === "error") call.reject(new Error(msg.message));
    else call.resolve(msg);
  }

  #crash(message) {
    this.#broken = new Error(`the matte module crashed: ${message}`);
    for (const call of this.#calls.values()) call.reject(this.#broken);
    this.#calls.clear();
    this.#end();
  }

  #end() {
    for (const w of this.#workers) w.end();
    this.#workers = [];
    this.#compute = null;
    this.#memory = null;
  }

  /** Restarts after a crash or a cancelled one-thread run, reloading the model. */
  async #ready() {
    if (this.#compute && !this.#broken) return;
    this.#end();
    this.#broken = null;
    await this.#start(this.#source, this.#options);
    if (this.#modelSource) await this.#call({ kind: "model", source: this.#modelSource });
  }

  #call(message, transfer = [], onProgress) {
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#calls.set(id, { resolve, reject, onProgress });
      this.#compute.post({ ...message, id }, transfer);
    });
  }

  /**
   * Loads a model (a `.matte` file from `convert.mjs`): a URL, a list of
   * URLs whose contents are concatenated (a file split into parts), or the
   * bytes. `onProgress({ phase: "download", done, total })` reports bytes.
   * Resolves to `{ parameters, threads, bytes }`.
   */
  async loadModel(source, options = {}) {
    await this.#ready();
    const resolve = (u) => (typeof location !== "undefined" ? new URL(u, location.href).href : String(u));
    const src = source instanceof Uint8Array || source instanceof ArrayBuffer ? source : Array.isArray(source) ? source.map(resolve) : resolve(source);
    const result = await this.#call({ kind: "model", source: src }, [], options.onProgress);
    this.#modelSource = src;
    return { parameters: result.parameters, threads: result.threads, bytes: result.bytes };
  }

  /**
   * The alpha mask of an image: an `ImageData` (or `{ data, width, height }`
   * with RGBA bytes). Options: `size` (the model's input size; default its
   * own, 1024 for IS-Net), `onProgress({ phase: "run", done, total })`,
   * `signal` (an AbortSignal; aborting rejects with an AbortError), `raw`
   * (also return the model's output, `size` x `size` floats, as `raw`).
   * Resolves to `{ mask, width, height, ms, arenaBytes, memoryBytes }`.
   */
  async run(image, options = {}) {
    await this.#ready();
    const { width, height } = image;
    const data = image.data;
    if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0) throw new RangeError("width and height must be positive integers");
    if (!data || data.length !== width * height * 4) throw new RangeError(`expected ${width * height * 4} RGBA bytes`);
    const signal = options.signal;
    if (signal?.aborted) throw abortError();
    const pixels = new Uint8Array(data).buffer; // a copy, given to the worker
    const pending = this.#call({ kind: "run", pixels, width, height, size: options.size ?? 0, raw: !!options.raw }, [pixels], options.onProgress);
    let onAbort = null;
    if (signal) {
      onAbort = () => {
        if (this.threaded && this.#memory) {
          // The run checks this word between layers.
          Atomics.store(new Int32Array(this.#memory.buffer), this.#cancelPointer >>> 2, 1);
        } else {
          // One thread cannot be interrupted: end the worker (the next call starts again).
          this.#crash("cancelled");
        }
      };
      signal.addEventListener("abort", onAbort, { once: true });
    }
    try {
      const r = await pending;
      // Aborted: reject even if the run finished before it saw the request.
      if (r.cancelled || signal?.aborted) throw abortError();
      const result = { mask: r.mask, width, height, ms: r.ms, arenaBytes: r.arenaBytes, memoryBytes: r.memoryBytes };
      if (r.raw) result.raw = r.raw;
      return result;
    } catch (error) {
      if (signal?.aborted) {
        this.#broken = this.threaded ? null : this.#broken;
        throw abortError();
      }
      throw error;
    } finally {
      if (onAbort) signal.removeEventListener("abort", onAbort);
    }
  }

  /** For benchmarks: the Winograd tile, 0 (off), 2 or 4 (the default). */
  async setWinograd(tile) {
    await this.#ready();
    await this.#call({ kind: "winograd", tile });
  }

  /** Ends the workers. */
  close() {
    this.#modelSource = null;
    this.#end();
  }
}

function abortError() {
  try {
    return new DOMException("The run was cancelled", "AbortError");
  } catch {
    const e = new Error("The run was cancelled");
    e.name = "AbortError";
    return e;
  }
}
