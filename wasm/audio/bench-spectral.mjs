// node wasm/audio/bench-spectral.mjs <ts-ref.mjs> [audio.wasm]
// The spectral mask and the spectrogram against the TypeScript they replace
// in LimeKit (lib/spectrogram.ts and studio/audio/spectral.ts), on four
// minutes of stereo at 44.1 kHz, and the spectrogram of an hour, with the
// parity of the results. Not shipped.
//
// <ts-ref.mjs> is LimeKit's code bundled for node, from lime-kit-next:
//   printf '%s\n' "export { SpectrogramBuilder } from './src/lib/spectrogram';" \
//     "export { applySpectralEdits } from './src/components/tools/studio/audio/spectral';" > entry.ts
//   npx rolldown entry.ts --format esm --file ts-ref.mjs
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { AudioEngine } from "./audio.js";
import { testSignal } from "./bench.js";

const [refPath, wasmPath = "target/wasm32-unknown-unknown/release/limetools_audio_wasm.wasm"] = process.argv.slice(2);
if (!refPath) throw new Error("usage: node wasm/audio/bench-spectral.mjs <ts-ref.mjs> [audio.wasm]");
const ts = await import(pathToFileURL(refPath).href);
const audio = await AudioEngine.load(readFileSync(wasmPath));
const rate = 44100;
const runs = 3;

const best = (f) => {
  let b = Infinity, r;
  for (let i = 0; i < runs; i++) {
    const t = performance.now();
    r = f();
    b = Math.min(b, performance.now() - t);
  }
  return [b, r];
};
const toTs = (e) => ({ fromUs: (e.fromFrame / rate) * 1e6, toUs: (e.toFrame / rate) * 1e6, loHz: e.loHz, hiHz: e.hiHz, gainDb: e.gainDb, feather: e.feather, on: true });
const rms = (a, b) => {
  let s = 0;
  for (let i = 0; i < a.length; i++) s += (a[i] - b[i]) ** 2;
  return Math.sqrt(s / Math.max(1, a.length));
};
const identical = (a, b, from, to) => {
  for (let i = from; i < to; i++) if (!Object.is(a[i], b[i])) return false;
  return true;
};
const cells = (a, b) => {
  let differ = 0, worst = 0;
  for (let i = 0; i < a.length; i++) {
    const d = Math.abs(a[i] - b[i]);
    if (d) { differ++; worst = Math.max(worst, d); }
  }
  return `${differ} of ${a.length} cells differ (at most ${worst} step${worst === 1 ? "" : "s"})`;
};
const rows = [];
const row = (label, tsMs, rsMs, parity) => {
  rows.push([label, tsMs, rsMs, parity]);
  console.log(`${label}: TS ${Math.round(tsMs)} ms, Rust ${Math.round(rsMs)} ms (${(tsMs / rsMs).toFixed(1)}x); ${parity}`);
};

const x = testSignal(rate, 240);
const n = x[0].length;

// The whole recording under one box (a 19 kHz whine removed, feathered).
{
  const edits = [{ fromFrame: 0, toFrame: n, loHz: 18000, hiHz: 20000, gainDb: -120, feather: 0.2 }];
  const [tsMs, a] = best(() => ts.applySpectralEdits(x, rate, edits.map(toTs)));
  const [rsMs, b] = best(() => audio.spectralMask(x, rate, edits));
  row("mask, one box over all 4 min", tsMs, rsMs, `RMS ${rms(a[0], b[0]).toExponential(1)} / ${rms(a[1], b[1]).toExponential(1)}`);
}

// A 2 s box: TypeScript transforms only its frames but copies the whole
// recording; Rust computes the span it changes (`range`), to patch in.
{
  const edits = [
    { fromFrame: 120 * rate, toFrame: 122 * rate, loHz: 200, hiHz: 4000, gainDb: -12, feather: 0.3 },
  ];
  const [tsMs, a] = best(() => ts.applySpectralEdits(x, rate, edits.map(toTs)));
  const span = audio.spectralSpan(n, rate, edits);
  const [rsMs, b] = best(() => audio.spectralMask(x, rate, edits, { range: audio.spectralSpan(n, rate, edits) }));
  const [wholeMs, w] = best(() => audio.spectralMask(x, rate, edits));
  const outside = identical(a[0], w[0], 0, span[0]) && identical(a[0], w[0], span[1], n) && identical(a[1], w[1], 0, span[0]) && identical(a[1], w[1], span[1], n);
  const inRange = identical(b[0], w[0].subarray(span[0], span[1]), 0, span[1] - span[0]);
  row(
    "mask, a 2 s box (Rust: its range)",
    tsMs,
    rsMs,
    `RMS ${rms(a[0].subarray(span[0], span[1]), b[0]).toExponential(1)}; range = whole ${inRange}; outside the span bit-identical ${outside}`,
  );
  row("mask, a 2 s box (Rust: whole signal)", tsMs, wholeMs, `RMS ${rms(a[0], w[0]).toExponential(1)}`);
}

// The spectrogram of the four minutes, in 2^18-frame chunks as the worker feeds it.
{
  const step = 1 << 18;
  const tsSpec = () => {
    const b = new ts.SpectrogramBuilder({ sampleRate: rate, channels: 2, expectedFrames: n });
    for (let at = 0; at < n; at += step) b.push(x.map((c) => c.subarray(at, Math.min(n, at + step))));
    return b.finish();
  };
  const [tsMs, a] = best(tsSpec);
  const [rsMs, b] = best(() => audio.spectrogram(x, rate));
  row("spectrogram, 4 min", tsMs, rsMs, cells(a.data, b.data));
  // A 2 s span recomputed after an edit, against a full rebuild.
  const p = audio.spectrogramBuilder({ channels: 2, sampleRate: rate, expectedFrames: n });
  const [spanMs] = best(() => p.columns(x, 120 * rate, 122 * rate));
  p.free();
  row("spectrogram, 2 s span recomputed (TS: rebuild)", tsMs, spanMs, "");
}

// An hour, generated a chunk at a time and fed to both (only the pushes are timed).
{
  const secs = 3600;
  const total = rate * secs;
  const step = 1 << 18;
  const chunk = (at) => {
    const m = Math.min(step, total - at);
    const l = new Float32Array(m), r = new Float32Array(m);
    let s = (at * 2654435761) >>> 0;
    for (let i = 0; i < m; i++) {
      const t = (at + i) / rate;
      s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
      const noise = s / 4294967296 - 0.5;
      const tone = 0.2 * Math.sin(2 * Math.PI * (220 + 20 * Math.sin(t / 7)) * t) + 0.05 * Math.sin(2 * Math.PI * 3100 * t);
      l[i] = tone + 0.05 * noise;
      r[i] = 0.8 * tone - 0.04 * noise;
    }
    return [l, r];
  };
  const tb = new ts.SpectrogramBuilder({ sampleRate: rate, channels: 2, expectedFrames: total });
  const rb = audio.spectrogramBuilder({ channels: 2, sampleRate: rate, expectedFrames: total });
  let tsMs = 0, rsMs = 0;
  for (let at = 0; at < total; at += step) {
    const c = chunk(at);
    let t = performance.now();
    tb.push(c);
    tsMs += performance.now() - t;
    t = performance.now();
    rb.push(c);
    rsMs += performance.now() - t;
  }
  let t = performance.now();
  const a = tb.finish();
  tsMs += performance.now() - t;
  t = performance.now();
  const b = rb.result();
  rsMs += performance.now() - t;
  rb.free();
  row(`spectrogram, 60 min (${b.columns} columns, hop ${b.hop})`, tsMs, rsMs, cells(a.data, b.data));
}

console.log(`\n| 44.1 kHz stereo (node ${process.version}) | TypeScript | Rust (wasm SIMD) | speed-up | parity |\n|---|--:|--:|--:|---|`);
for (const [label, tsMs, rsMs, parity] of rows) {
  console.log(`| ${label} | ${Math.round(tsMs).toLocaleString("en")} ms | ${Math.round(rsMs).toLocaleString("en")} ms | ${(tsMs / rsMs).toFixed(1)}x | ${parity} |`);
}
