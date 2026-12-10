// limetools matte: the worker's side. `matte.js` starts this file in every
// worker it makes and tells each, in its first message, what it is:
//
// - the compute worker: holds the module's first instance, loads the model
//   and runs images. A worker, because a run waits for its threads, and a
//   page's main thread may not wait.
// - a pool worker (threaded module only): one thread of the module to be.
//   It instantiates the same compiled module on the same shared memory and
//   sleeps on a word of the control block until the module's
//   `thread-spawn` hands it a thread to run.
//
// A plain script with no imports or exports, so it starts as a classic
// worker in every browser and under node's worker_threads.
//
// The control block is an Int32Array over a SharedArrayBuffer:
//   [0] the last thread id given out
//   [1] bumped whenever a pool worker becomes idle (spawn waits on it)
//   [8 + 4 * slot + 0] the slot's state (below)
//   [8 + 4 * slot + 1] the thread id to run
//   [8 + 4 * slot + 2] the argument of `wasi_thread_start`
"use strict";

(function () {
  const STARTING = 0;
  const IDLE = 1;
  const RUNNING = 2;
  const BASE = 8;
  const SLOT_WORDS = 4;
  const SPAWN_WAIT_MS = 10000;
  const EAGAIN = 6;
  const EBADF = 8;
  const ENOSYS = 52;

  let said = "";

  /** The imports: the progress callback, thread-spawn, and WASI stubs. */
  function imports(module, memory, control, slots, onProgress) {
    const view = () => new DataView((memory ?? exportsMemory()).buffer);
    let exportsMemory = () => null;
    const env = {
      progress: (done, total) => onProgress(done, total),
    };
    if (memory) env.memory = memory;
    const wasi = {
      environ_sizes_get: (count, size) => {
        view().setUint32(count, 0, true);
        view().setUint32(size, 0, true);
        return 0;
      },
      environ_get: () => 0,
      clock_time_get: (clock, _precision, pointer) => {
        const ms = clock === 0 ? Date.now() : performance.now();
        view().setBigUint64(pointer, BigInt(Math.round(ms * 1e6)), true);
        return 0;
      },
      fd_write: (fd, iovs, count, written) => {
        let total = 0;
        const dv = view();
        for (let i = 0; i < count; i++) {
          const p = dv.getUint32(iovs + 8 * i, true);
          const n = dv.getUint32(iovs + 8 * i + 4, true);
          if (fd === 1 || fd === 2) {
            const bytes = new Uint8Array(dv.buffer, p, n).slice();
            said = (said + new TextDecoder().decode(bytes)).slice(-2048);
          }
          total += n;
        }
        dv.setUint32(written, total, true);
        return 0;
      },
      sched_yield: () => 0,
      proc_exit: (code) => {
        throw new Error(`the module exited with code ${code}`);
      },
    };
    const given = { env, wasi_snapshot_preview1: {}, wasi: {} };
    // Every import the module names gets an answer; ones not listed above
    // fail with ENOSYS (or EBADF for file descriptors).
    for (const imp of WebAssembly.Module.imports(module)) {
      if (imp.kind !== "function") continue;
      if (imp.module === "wasi_snapshot_preview1") {
        given.wasi_snapshot_preview1[imp.name] = wasi[imp.name] ?? (() => (imp.name.startsWith("fd_") ? EBADF : ENOSYS));
      } else if (imp.module === "wasi" && imp.name === "thread-spawn") {
        given.wasi["thread-spawn"] = (argument) => spawn(control, slots, argument);
      }
    }
    return { given, setMemory: (f) => { exportsMemory = f; } };
  }

  /** Wakes an idle pool worker to run a thread; returns its id or -EAGAIN. */
  function spawn(control, slots, argument) {
    const began = Date.now();
    for (;;) {
      const generation = Atomics.load(control, 1);
      for (let slot = 0; slot < slots; slot++) {
        const state = BASE + SLOT_WORDS * slot;
        if (Atomics.compareExchange(control, state, IDLE, RUNNING + 100) !== IDLE) continue;
        const id = (Atomics.add(control, 0, 1) % 0x1ffffffe) + 1;
        Atomics.store(control, state + 1, id);
        Atomics.store(control, state + 2, argument);
        Atomics.store(control, state, RUNNING);
        Atomics.notify(control, state);
        return id;
      }
      if (Date.now() - began > SPAWN_WAIT_MS) return -EAGAIN;
      Atomics.wait(control, 1, generation, 50);
    }
  }

  function reason(error) {
    const message = error && error.message ? error.message : String(error);
    const words = said.trim();
    said = "";
    return words ? `${message}: ${words}` : message;
  }

  /** A pool worker: sleeps until given a thread, runs it, sleeps again. */
  function pool(post, { module, memory, controlBuffer, slots, slot }) {
    const control = new Int32Array(controlBuffer);
    const state = BASE + SLOT_WORDS * slot;
    const { given } = imports(module, memory, control, slots, () => {});
    WebAssembly.instantiate(module, given).then((instance) => {
      Atomics.store(control, state, IDLE);
      Atomics.add(control, 1, 1);
      Atomics.notify(control, 1);
      post({ kind: "ready" });
      for (;;) {
        let now = Atomics.load(control, state);
        while (now !== RUNNING) {
          Atomics.wait(control, state, now);
          now = Atomics.load(control, state);
        }
        try {
          instance.exports.wasi_thread_start(Atomics.load(control, state + 1), Atomics.load(control, state + 2));
        } catch (error) {
          post({ kind: "crashed", message: reason(error) });
          return;
        }
        Atomics.store(control, state, IDLE);
        Atomics.add(control, 1, 1);
        Atomics.notify(control, 1);
      }
    }, (error) => post({ kind: "crashed", message: `a thread could not start: ${reason(error)}` }));
  }

  /** Fetches one or more URLs into one buffer, reporting progress. */
  async function fetchAll(urls, onBytes) {
    const responses = await Promise.all(urls.map(async (url) => {
      const r = await fetch(url);
      if (!r.ok) throw new Error(`could not load ${url}: ${r.status} ${r.statusText}`);
      return r;
    }));
    const lengths = responses.map((r) => Number(r.headers.get("content-length") || 0));
    const known = lengths.every((n) => n > 0) && responses.every((r) => !r.headers.get("content-encoding"));
    const parts = [];
    let loaded = 0;
    const total = known ? lengths.reduce((a, b) => a + b, 0) : 0;
    await Promise.all(responses.map(async (r, i) => {
      const chunks = [];
      const reader = r.body.getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks.push(value);
        loaded += value.length;
        onBytes(loaded, total);
      }
      parts[i] = chunks;
    }));
    return parts.flat();
  }

  /** The compute worker. */
  function compute(post, listen, { module, memory, controlBuffer, slots, threads }) {
    const shared = Boolean(memory);
    let current = null; // id of the call in flight, for progress
    let lastPost = 0;
    const { given, setMemory } = imports(module, memory, shared ? new Int32Array(controlBuffer) : null, slots, (done, total) => {
      const now = Date.now();
      if (now - lastPost >= 30 || done >= total) {
        lastPost = now;
        post({ kind: "progress", id: current, phase: "run", done, total });
      }
    });
    let exports;
    const buffer = () => (shared ? memory.buffer : exports.memory.buffer);
    const text = (p, n) => new TextDecoder().decode(new Uint8Array(buffer(), p >>> 0, n >>> 0).slice());
    const message = () => text(exports.message_ptr(), exports.message_len());

    const calls = {
      async model({ id, source }) {
        let pieces;
        if (source instanceof ArrayBuffer || ArrayBuffer.isView(source)) {
          pieces = [new Uint8Array(source.buffer ?? source, source.byteOffset ?? 0, source.byteLength)];
        } else {
          const urls = Array.isArray(source) ? source : [source];
          pieces = await fetchAll(urls.map(String), (loaded, total) => post({ kind: "progress", id, phase: "download", done: loaded, total }));
        }
        const length = pieces.reduce((a, p) => a + p.length, 0);
        const pointer = exports.model_buffer(length) >>> 0;
        if (!pointer && length) throw new Error("not enough memory for the model");
        let at = pointer;
        for (const p of pieces) {
          new Uint8Array(buffer(), at, p.length).set(p);
          at += p.length;
        }
        const code = exports.load_model(threads);
        if (code !== 0) throw new Error(`the model was refused: ${message()}`);
        return { parameters: exports.parameters(), threads: exports.threads(), bytes: length };
      },
      async run({ pixels, width, height, size, raw }) {
        const length = width * height * 4;
        const pointer = exports.pixels(length) >>> 0;
        if (!pointer) throw new Error("not enough memory for the image");
        new Uint8Array(buffer(), pointer, length).set(new Uint8Array(pixels));
        const t = performance.now();
        const code = exports.run(width, height, size);
        const ms = performance.now() - t;
        if (code === -5) return { cancelled: true };
        if (code !== 0) throw new Error(message());
        const mask = new Uint8Array(buffer(), exports.mask_ptr() >>> 0, exports.mask_len() >>> 0).slice();
        const result = { mask, ms, arenaBytes: exports.arena_bytes(), memoryBytes: buffer().byteLength, transfer: [mask.buffer] };
        if (raw) {
          const p = exports.raw_output() >>> 0;
          result.raw = new Float32Array(new Float32Array(buffer(), p, exports.raw_len() >>> 0));
          result.transfer.push(result.raw.buffer);
        }
        return result;
      },
      async winograd({ tile }) {
        exports.set_winograd(tile);
        return {};
      },
    };

    WebAssembly.instantiate(module, given).then((instance) => {
      exports = instance.exports;
      setMemory(() => (shared ? memory : exports.memory));
      if (shared) exports._initialize();
      const version = text(exports.version_ptr(), exports.version_len());
      listen(async (call) => {
        current = call.id;
        try {
          const result = await calls[call.kind](call);
          const transfer = result.transfer ?? [];
          delete result.transfer;
          post({ kind: "done", id: call.id, ...result }, transfer);
        } catch (error) {
          post({ kind: "error", id: call.id, message: reason(error) });
        }
      });
      post({ kind: "ready", version, cancelPointer: exports.cancel_ptr() >>> 0 });
    }, (error) => post({ kind: "crashed", message: `the module could not start: ${reason(error)}` }));
  }

  function start(post, listen) {
    let started = false;
    listen((first) => {
      if (started) return;
      started = true;
      if (first.role === "pool") pool(post, first);
      else compute(post, listen, first);
    });
  }

  if (typeof self !== "undefined" && typeof self.postMessage === "function" && typeof importScripts === "function") {
    start(
      (message, transfer) => self.postMessage(message, transfer || []),
      (handler) => {
        self.onmessage = (event) => handler(event.data);
      },
    );
  } else {
    // node: the same messages over worker_threads.
    import(["node", "worker_threads"].join(":")).then(({ parentPort }) => {
      let handle = null;
      parentPort.on("message", (data) => handle && handle(data));
      start(
        (message, transfer) => parentPort.postMessage(message, transfer || []),
        (handler) => {
          handle = handler;
        },
      );
    });
  }
})();
