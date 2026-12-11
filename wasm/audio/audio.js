// limetools audio: the JavaScript side of the module's contract.
// No bundler and no dependencies; an ES module that works in a page, a
// worker, or node.
//
//   import { AudioEngine } from "./audio.js";
//   const audio = await AudioEngine.load(new URL("./audio.wasm", import.meta.url));
//
//   // Whole signals (Float32Array per channel, as AudioBuffer gives them):
//   const faster = audio.stretch(channels, 44100, { speed: 1.5 });
//   const louder = audio.normalize(channels, 44100, { target: -14, ceiling: -1 });
//   const stats  = audio.loudness(channels, 44100); // { integrated, range, truePeak, … }
//   const gaps   = audio.silences(channels, 44100, { threshold: -40, minLength: 0.5 });
//   const clean  = audio.denoise(channels, 44100, { noise: [0, 22050], reduction: 18 });
//
//   // Or streaming, chunk by chunk, for files too long to hold twice:
//   const s = audio.stretcher({ channels: 2, sampleRate: 44100, speed: 1.5 });
//   for (const chunk of chunks) write(s.push(chunk));
//   write(s.flush()); s.free();
//
// Audio is planar Float32Array channels, or one interleaved Float32Array
// with { interleaved: true }. Zero-copy: `processor.input(frames)` returns
// views straight into the module's memory to fill (AudioBuffer's
// copyFromChannel can write there), and `processor.run(frames)` returns
// views of its output; both are valid until the next call into the module.
//
// A call that traps (out of memory) breaks the instance: it is replaced by
// a fresh one from the compiled module and the call throws; processors made
// before are gone (their next call throws too).

const METHODS = { wsola: 0, vocoder: 1 };
const SHAPES = { linear: 0, equalPower: 1, sCurve: 2, exponential: 3, logarithmic: 4 };
const CHUNK = 65536;

export class AudioEngine {
  /** `source` is a URL, a Response, an ArrayBuffer or a Uint8Array of `audio.wasm`. */
  static async load(source) {
    let bytes;
    if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
      bytes = source;
    } else {
      const response = source instanceof Response ? source : await fetch(source);
      if (!response.ok) throw new Error(`could not load audio.wasm: ${response.status} ${response.statusText}`);
      bytes = await response.arrayBuffer();
    }
    const { module, instance } = await WebAssembly.instantiate(bytes, {});
    return new AudioEngine(instance, module);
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

  // ---- Streaming processors ----

  /** Time-stretch (and pitch shift): `speed` 0.25 to 4, `pitch` ratio 0.25 to 4, `method` "wsola" (default) or "vocoder". */
  stretcher({ channels, sampleRate, speed = 1, pitch = 1, method = "wsola" }) {
    if (!(method in METHODS)) throw new RangeError(`unknown method ${method}`);
    return this.#make(channels, () => this.exports.stretch_new(channels, sampleRate, speed, pitch, METHODS[method]), {
      ratio: 1 / speed,
    });
  }

  /** Sample-rate conversion, `quality` "high" (default) or "fast". */
  resampler({ channels, from, to, quality = "high" }) {
    return this.#make(channels, () => this.exports.resample_new(channels, from, to, quality === "fast" ? 0 : 1), { ratio: to / from });
  }

  /** Gain (dB), then a look-ahead true-peak limiter at `ceiling` dBTP. */
  limiter({ channels, sampleRate, gainDb = 0, ceiling = -1, releaseMs = 100, lookaheadMs = 5 }) {
    return this.#make(channels, () => this.exports.limiter_new(channels, sampleRate, gainDb, ceiling, releaseMs, lookaheadMs), { ratio: 1 });
  }

  /** Gain (dB) and fades (in frames) over a stream of `frames` frames. */
  fader({ channels, frames, fadeIn = 0, fadeOut = 0, shape = "linear", gainDb = 0 }) {
    if (!(shape in SHAPES)) throw new RangeError(`unknown fade shape ${shape}`);
    return this.#make(channels, () => this.exports.fader_new(channels, frames, fadeIn, fadeOut, SHAPES[shape], gainDb), { ratio: 1 });
  }

  /** A loudness meter: `push` chunks, then `result()`. */
  meter({ channels, sampleRate }) {
    const p = this.#make(channels, () => this.exports.meter_new(channels, sampleRate), { ratio: 0 });
    p.result = () => {
      const e = this.exports;
      if (!p.ended) p.flush();
      const ptr = this.#guard(() => e.meter_result(p.handle)) >>> 0;
      const v = new Float64Array(e.memory.buffer, ptr, 7 + channels);
      const n = e.meter_series_len(p.handle);
      const series = (kind) => new Float32Array(new Float32Array(e.memory.buffer, e.meter_series(p.handle, kind) >>> 0, n));
      return {
        integrated: v[0], range: v[1], momentaryMax: v[2], shortTermMax: v[3], truePeak: v[4], samplePeak: v[5],
        duration: v[6], channelTruePeaks: Array.from(v.subarray(7)), momentary: series(0), shortTerm: series(1),
      };
    };
    return p;
  }

  /** A level envelope (dBFS RMS of the loudest channel per `hop` frames): `push` chunks, then `result()` = Float32Array. */
  levelMeter({ channels, hop }) {
    const p = this.#make(channels, () => this.exports.levels_new(channels, hop), { ratio: 0 });
    p.result = () => {
      const e = this.exports;
      if (!p.ended) p.flush();
      const n = e.levels_len(p.handle);
      return new Float32Array(new Float32Array(e.memory.buffer, e.levels_ptr(p.handle) >>> 0, n));
    };
    return p;
  }

  /**
   * A spectral-gate denoiser: `profile(chunk)` with noise-only audio first,
   * then `push` the signal and `flush`. `reduction` is how far noise is
   * turned down (dB, 0 to 60), `sensitivity` how far above the noise's
   * spread a sound must be to be kept (0 to 4; lower keeps more).
   */
  denoiser({ channels, sampleRate, reduction = 18, sensitivity = 1.5 }) {
    const p = this.#make(channels, () => this.exports.denoise_new(channels, sampleRate, reduction, sensitivity), { ratio: 1 });
    p.profile = (chunk) => {
      const frames = chunk[0].length;
      const views = p.input(frames);
      for (let c = 0; c < channels; c++) views[c].set(chunk[c]);
      p.run(frames, { profile: true });
    };
    return p;
  }

  /** Min/max peaks: `push` chunks, then `result()` = levels[l][channel] = Float32Array [min, max, …], bin · 2^l samples a pair. */
  peakBuilder({ channels, binSize = 256 }) {
    const p = this.#make(channels, () => this.exports.peaks_new(channels, binSize), { ratio: 0 });
    p.result = () => {
      const e = this.exports;
      if (!p.ended) p.flush();
      const levels = [];
      const count = e.peaks_levels(p.handle);
      for (let l = 0; l < count; l++) {
        const pairs = e.peaks_level_len(p.handle, l);
        const chans = [];
        for (let c = 0; c < channels; c++) {
          chans.push(new Float32Array(new Float32Array(e.memory.buffer, e.peaks_level(p.handle, l, c) >>> 0, 2 * pairs)));
        }
        levels.push({ binSize: binSize * 2 ** l, channels: chans });
      }
      return levels;
    };
    return p;
  }

  // ---- Whole signals ----

  /** Stretches whole channels; returns new channels, exactly round(length / speed) long. */
  stretch(channels, sampleRate, { speed = 1, pitch = 1, method = "wsola", onProgress } = {}) {
    const p = this.stretcher({ channels: channels.length, sampleRate, speed, pitch, method });
    return this.#runAll(p, channels, Math.round(channels[0].length / speed), onProgress);
  }

  /** Resamples whole channels to `to` Hz. */
  resample(channels, from, to, { quality = "high", onProgress } = {}) {
    const p = this.resampler({ channels: channels.length, from, to, quality });
    return this.#runAll(p, channels, Math.round((channels[0].length * to) / from), onProgress);
  }

  /** EBU R128 / BS.1770-4 measurement of whole channels (LUFS, LU, dBTP, dBFS; -Infinity for silence). */
  loudness(channels, sampleRate, { onProgress } = {}) {
    const m = this.meter({ channels: channels.length, sampleRate });
    try {
      this.#feed(m, channels, onProgress);
      return m.result();
    } finally {
      m.free();
    }
  }

  /**
   * Loudness normalisation: measures, applies the gain that reaches
   * `target` LUFS, and keeps the true peak under `ceiling` dBTP with the
   * limiter. Returns { channels, gainDb, before } (before = the measurement).
   */
  normalize(channels, sampleRate, { target = -14, ceiling = -1, onProgress } = {}) {
    const half = onProgress ? (f) => onProgress(f / 2) : undefined;
    const before = this.loudness(channels, sampleRate, { onProgress: half });
    const gainDb = Number.isFinite(before.integrated) ? target - before.integrated : 0;
    const out = this.limit(channels, sampleRate, { gainDb, ceiling, onProgress: onProgress && ((f) => onProgress(0.5 + f / 2)) });
    return { channels: out, gainDb, before };
  }

  /** Gain (dB) and a true-peak limiter at `ceiling` dBTP (pass ceiling: 0 for "just do not clip"). */
  limit(channels, sampleRate, { gainDb = 0, ceiling = -1, onProgress } = {}) {
    const p = this.limiter({ channels: channels.length, sampleRate, gainDb, ceiling });
    return this.#runAll(p, channels, channels[0].length, onProgress);
  }

  /** Gain and fades, with times in seconds. */
  fade(channels, sampleRate, { fadeIn = 0, fadeOut = 0, shape = "linear", gainDb = 0 } = {}) {
    const frames = channels[0].length;
    const p = this.fader({ channels: channels.length, frames, fadeIn: Math.round(fadeIn * sampleRate), fadeOut: Math.round(fadeOut * sampleRate), shape, gainDb });
    return this.#runAll(p, channels, frames);
  }

  /** The level envelope of whole channels: dBFS RMS of the loudest channel per `hop` frames (default 10 ms). */
  levels(channels, sampleRate, { hop = Math.max(1, Math.round(sampleRate / 100)), onProgress } = {}) {
    const m = this.levelMeter({ channels: channels.length, hop });
    try {
      this.#feed(m, channels, onProgress);
      return m.result();
    } finally {
      m.free();
    }
  }

  /**
   * Silent spans in a level envelope (from `levels`): runs quieter than
   * `threshold` dBFS lasting at least `minLength` frames, shrunk by
   * `padding` frames on each side next to sound (leading and trailing
   * silence are not padded at the file's ends). Returns [[start, end), …]
   * in frames; `frames` is the signal's length.
   */
  findSilences(levels, { hop, frames, threshold = -40, minLength = 0, padding = 0 }) {
    const e = this.exports;
    const n = levels.length;
    const ptr = this.#guard(() => e.scratch(n)) >>> 0;
    if (!ptr && n) throw new RangeError(this.#error());
    new Float32Array(e.memory.buffer, ptr, n).set(levels);
    const count = this.#guard(() => e.find_silences(n, hop, frames, threshold, Math.round(minLength), Math.round(padding)));
    if (count < 0) throw new RangeError(this.#error());
    const v = new Float64Array(e.memory.buffer, e.spans_ptr() >>> 0, 2 * count);
    return Array.from({ length: count }, (_, i) => [v[2 * i], v[2 * i + 1]]);
  }

  /** Silent spans of whole channels, with times in seconds: { threshold (dBFS), minLength, padding }. */
  silences(channels, sampleRate, { threshold = -40, minLength = 0.5, padding = 0.1 } = {}) {
    const hop = Math.max(1, Math.round(sampleRate / 100));
    const levels = this.levels(channels, sampleRate, { hop });
    return this.findSilences(levels, { hop, frames: channels[0].length, threshold, minLength: minLength * sampleRate, padding: padding * sampleRate });
  }

  /**
   * Denoises whole channels. The noise profile is `noise`: [start, end)
   * frames of `channels`, or channels of noise-only audio. `reduction` dB,
   * `sensitivity` 0 to 4 (see `denoiser`).
   */
  denoise(channels, sampleRate, { noise, reduction = 18, sensitivity = 1.5, onProgress } = {}) {
    const p = this.denoiser({ channels: channels.length, sampleRate, reduction, sensitivity });
    const prof = Array.isArray(noise) && typeof noise[0] === "number"
      ? channels.map((c) => c.subarray(Math.max(0, noise[0]), Math.min(c.length, noise[1])))
      : noise;
    if (!prof || !prof[0]?.length) {
      p.free();
      throw new RangeError("denoise needs a noise profile");
    }
    try {
      for (let i = 0; i < prof[0].length; i += CHUNK) p.profile(prof.map((c) => c.subarray(i, i + CHUNK)));
    } catch (error) {
      p.free();
      throw error;
    }
    return this.#runAll(p, channels, channels[0].length, onProgress);
  }

  /** Waveform peaks: `{ bins }` gives one level of exactly that many pairs; `{ binSize }` a pyramid. */
  peaks(channels, { bins, binSize = 256 } = {}) {
    const n = channels[0].length;
    if (bins) {
      // One pass at the finest useful bin, then folded to exactly `bins`.
      return channels.map((ch) => {
        const out = new Float32Array(2 * bins);
        for (let b = 0; b < bins; b++) {
          const a = Math.floor((b * n) / bins);
          const e = Math.max(a + 1, Math.floor(((b + 1) * n) / bins));
          let lo = Infinity, hi = -Infinity;
          for (let i = a; i < e && i < n; i++) { const v = ch[i]; if (v < lo) lo = v; if (v > hi) hi = v; }
          out[2 * b] = a < n ? lo : 0;
          out[2 * b + 1] = a < n ? hi : 0;
        }
        return out;
      });
    }
    const p = this.peakBuilder({ channels: channels.length, binSize });
    try {
      this.#feed(p, channels);
      return p.result();
    } finally {
      p.free();
    }
  }

  // ---- internals ----

  #runAll(p, channels, expected, onProgress) {
    const out = channels.map(() => new Float32Array(expected));
    let at = 0;
    const take = (views) => {
      const n = Math.min(views[0]?.length ?? 0, expected - at);
      for (let c = 0; c < out.length; c++) out[c].set(n === views[c].length ? views[c] : views[c].subarray(0, n), at);
      at += n;
    };
    try {
      const n = channels[0].length;
      for (let i = 0; i < n || i === 0; i += CHUNK) {
        const e = Math.min(n, i + CHUNK);
        const views = p.input(e - i);
        for (let c = 0; c < channels.length; c++) views[c].set(channels[c].subarray(i, e));
        take(p.run(e - i, { final: e >= n }));
        onProgress?.(e / Math.max(1, n));
        if (e >= n) break;
      }
    } finally {
      p.free();
    }
    return out;
  }

  #feed(p, channels, onProgress) {
    const n = channels[0].length;
    for (let i = 0; i < n || i === 0; i += CHUNK) {
      const e = Math.min(n, i + CHUNK);
      const views = p.input(e - i);
      for (let c = 0; c < channels.length; c++) views[c].set(channels[c].subarray(i, e));
      p.run(e - i, { final: e >= n });
      onProgress?.(e / Math.max(1, n));
      if (e >= n) break;
    }
  }

  #error() {
    const e = this.exports;
    return new TextDecoder().decode(new Uint8Array(e.memory.buffer, e.error_ptr() >>> 0, e.error_len() >>> 0));
  }

  #guard(f) {
    try {
      return f();
    } catch (error) {
      // A trap: nothing more is called on this instance.
      this.exports = new WebAssembly.Instance(this.module, {}).exports;
      this.generation++;
      throw new Error(`the audio module crashed (${error.message}) and was reloaded`);
    }
  }

  #make(channels, create, { ratio }) {
    if (!Number.isInteger(channels) || channels < 1) throw new RangeError("channels must be a positive integer");
    const handle = this.#guard(create);
    if (!handle) throw new RangeError(this.#error());
    return new Processor(this, handle, channels, this.generation, ratio, (f) => this.#guard(f), () => this.#error());
  }
}

/** A streaming processor: see AudioEngine. */
export class Processor {
  constructor(engine, handle, channels, generation, ratio, guard, error) {
    this.engine = engine;
    this.handle = handle;
    this.channels = channels;
    this.generation = generation;
    this.ratio = ratio;
    this.ended = false;
    this.guard = guard;
    this.error = error;
    this.inputFrames = 0;
  }

  #live() {
    if (this.engine.generation !== this.generation) throw new Error("this processor was lost when the module was reloaded");
    if (!this.handle) throw new Error("this processor was freed");
  }

  /**
   * Views into the module's input buffer for `frames` frames: one per
   * channel, or (`{ interleaved: true }`) one of frames × channels. Fill
   * them, then call `run`. Valid until the next call into the module.
   */
  input(frames, { interleaved = false } = {}) {
    this.#live();
    const e = this.engine.exports;
    const ptr = this.guard(() => e.input(this.handle, frames)) >>> 0;
    if (!ptr) throw new RangeError(this.error());
    this.inputFrames = frames;
    if (interleaved) return new Float32Array(e.memory.buffer, ptr, frames * this.channels);
    return Array.from({ length: this.channels }, (_, c) => new Float32Array(e.memory.buffer, ptr + 4 * c * frames, frames));
  }

  /**
   * Processes the `frames` frames written into `input(frames)`. With
   * `final: true` this is the end of the stream and everything still held
   * comes out (`profile: true` feeds a denoiser's noise profile instead). Returns views of the output (per channel, or interleaved),
   * valid until the next call into the module.
   */
  run(frames, { final = false, interleaved = false, outputInterleaved = interleaved, profile = false } = {}) {
    this.#live();
    if (this.ended) throw new Error("the stream already ended");
    const e = this.engine.exports;
    const flags = (interleaved ? 1 : 0) | (outputInterleaved ? 2 : 0) | (final ? 4 : 0) | (profile ? 8 : 0);
    const made = this.guard(() => e.process(this.handle, frames, flags));
    if (made < 0) throw new RangeError(this.error());
    if (final) this.ended = true;
    if (outputInterleaved) {
      return new Float32Array(e.memory.buffer, e.output_interleaved(this.handle) >>> 0, made * this.channels);
    }
    return Array.from({ length: this.channels }, (_, c) => new Float32Array(e.memory.buffer, e.output(this.handle, c) >>> 0, made));
  }

  /**
   * Copies `chunk` in (Float32Array per channel, or one interleaved
   * Float32Array with `{ interleaved: true }`), processes it, and returns
   * a copy of the output in the same layout.
   */
  push(chunk, { interleaved = false, final = false } = {}) {
    const frames = interleaved ? chunk.length / this.channels : chunk[0].length;
    const views = this.input(frames, { interleaved });
    if (interleaved) views.set(chunk);
    else for (let c = 0; c < this.channels; c++) views[c].set(chunk[c]);
    const out = this.run(frames, { final, interleaved });
    return interleaved ? new Float32Array(out) : out.map((v) => new Float32Array(v));
  }

  /** Ends the stream and returns what was still held (copies). */
  flush({ interleaved = false } = {}) {
    this.input(0, { interleaved });
    const out = this.run(0, { final: true, interleaved });
    return interleaved ? new Float32Array(out) : out.map((v) => new Float32Array(v));
  }

  /** Releases the processor's memory in the module. */
  free() {
    if (this.handle && this.engine.generation === this.generation) this.engine.exports.destroy(this.handle);
    this.handle = 0;
  }
}
