// Benchmarks shared by bench.mjs (node) and bench.html (browsers): the
// module against the JavaScript WSOLA spike that motivated it (LimeKit's
// docs/plans/limetools-map/bench-spike.mjs, 2026-12), on three minutes of
// stereo at 44.1 kHz. Not shipped.

/** The spike's JavaScript WSOLA (mono, 30 ms Hann, ±10 ms search, every second sample correlated). */
export function wsolaJs(x, speed, rate) {
  const n = x.length, win = Math.max(64, (rate * 30 / 1000) | 0), hop = win >> 1, tol = (rate * 10 / 1000) | 0;
  const hann = new Float32Array(win);
  for (let i = 0; i < win; i++) hann[i] = 0.5 - 0.5 * Math.cos(2 * Math.PI * i / win);
  const outLen = ((n / speed) | 0) + win;
  const out = new Float32Array(outLen);
  let prev = 0, opos = 0;
  while (opos + win < outLen) {
    const nominal = (opos * speed) | 0;
    if (nominal + win + tol >= n) break;
    const nat = prev + hop, lo = Math.max(0, nominal - tol), hi = Math.min(nominal + tol, n - win);
    let bestK = nominal, bestC = -Infinity;
    if (opos > 0 && nat + hop <= n) {
      for (let k = lo; k <= hi; k++) {
        let c = 0;
        for (let j = 0; j < hop; j += 2) c += x[k + j] * x[nat + j];
        if (c > bestC) { bestC = c; bestK = k; }
      }
    }
    for (let j = 0; j < win; j++) out[opos + j] += x[bestK + j] * hann[j];
    prev = bestK;
    opos += hop;
  }
  return out.subarray(0, opos);
}

/** Three minutes of a busy stereo signal: chords, a bass, noise hits. */
export function testSignal(rate = 44100, secs = 180) {
  const n = rate * secs;
  const l = new Float32Array(n), r = new Float32Array(n);
  let s = 12345;
  for (let i = 0; i < n; i++) {
    const t = i / rate;
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    const noise = s / 4294967296 - 0.5;
    const hit = (t * 2) % 1 < 0.05 ? noise * (1 - ((t * 2) % 1) * 20) : 0;
    const tone = 0.2 * Math.sin(2 * Math.PI * 220 * t) + 0.1 * Math.sin(2 * Math.PI * 330 * t) + 0.05 * Math.sin(2 * Math.PI * 1250 * t);
    l[i] = tone + 0.4 * hit;
    r[i] = 0.8 * tone + 0.3 * hit;
  }
  return [l, r];
}

const best = (f, runs) => {
  let b = Infinity;
  for (let i = 0; i < runs; i++) {
    const t = performance.now();
    f();
    b = Math.min(b, performance.now() - t);
  }
  return b;
};

/** Returns rows [label, ms]. `engines` maps a name ("simd", "scalar") to a loaded AudioEngine. */
export function runBench(engines, { rate = 44100, secs = 180, runs = 3, channels = testSignal(rate, secs), log = () => {} } = {}) {
  const rows = [];
  const row = (label, ms) => { rows.push([label, Math.round(ms)]); log(`${label}: ${Math.round(ms)} ms`); };
  row("JS spike WSOLA 1.5x (stereo = 2 channels)", best(() => { wsolaJs(channels[0], 1.5, rate); wsolaJs(channels[1], 1.5, rate); }, Math.min(runs, 2)));
  for (const [name, audio] of Object.entries(engines)) {
    for (const speed of [1.5, 0.75]) {
      row(`${name} WSOLA ${speed}x`, best(() => audio.stretch(channels, rate, { speed, method: "wsola" }), runs));
      row(`${name} vocoder ${speed}x`, best(() => audio.stretch(channels, rate, { speed, method: "vocoder" }), runs));
    }
    row(`${name} pitch +3 semitones (WSOLA + resample)`, best(() => audio.stretch(channels, rate, { pitch: 2 ** (3 / 12) }), runs));
    row(`${name} loudness (R128 + true peak)`, best(() => audio.loudness(channels, rate), runs));
    row(`${name} normalize to -14 LUFS / -1 dBTP`, best(() => audio.normalize(channels, rate, { target: -14 }), runs));
    row(`${name} resample 44.1 -> 48 kHz`, best(() => audio.resample(channels, rate, 48000), runs));
    row(`${name} peaks (256-sample pyramid)`, best(() => audio.peaks(channels, { binSize: 256 }), runs));
  }
  return rows;
}
