// Proves the module in the browser's execution model under node: loads it,
// stretches, pitch-shifts, resamples, measures, normalises, fades, peaks,
// finds silences in, denoises, spectrally edits and draws spectrograms of synthetic audio through audio.js, and checks the results, the
// streaming and interleaved paths, and the errors.
// Run from the repository root after building for wasm32.
import { readFileSync } from "node:fs";
import { AudioEngine } from "./audio.js";

const wasmPath = process.argv[2] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_audio_wasm.wasm", import.meta.url);
const audio = await AudioEngine.load(readFileSync(wasmPath));
const failures = [];
const check = (condition, what) => { if (!condition) failures.push(what); };

const cargoVersion = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];
check(audio.version === cargoVersion, `version ${audio.version} vs Cargo.toml ${cargoVersion}`);

const rate = 44100;
const sine = (f, amp, secs, r = rate) => Float32Array.from({ length: Math.round(secs * r) }, (_, i) => amp * Math.sin((2 * Math.PI * f * i) / r));

/** The strongest frequency between lo and hi Hz (golden-section on a Hann-windowed DFT). */
function peakHz(x, r, lo, hi) {
  const n = x.length;
  const w = Float64Array.from(x, (v, i) => v * (0.5 - 0.5 * Math.cos((2 * Math.PI * i) / n)));
  const mag = (f) => {
    let re = 0, im = 0;
    const s = (2 * Math.PI * f) / r;
    for (let i = 0; i < n; i++) { re += w[i] * Math.cos(s * i); im -= w[i] * Math.sin(s * i); }
    return re * re + im * im;
  };
  let a = lo, b = hi;
  for (let k = 0; k < 40; k++) {
    const m1 = a + (b - a) * 0.382, m2 = a + (b - a) * 0.618;
    if (mag(m1) > mag(m2)) b = m2; else a = m1;
  }
  return (a + b) / 2;
}

// Time-stretch: length, pitch, both methods.
const tone = sine(440, 0.5, 2);
for (const method of ["wsola", "vocoder"]) {
  for (const speed of [0.5, 1.5, 4]) {
    const [y] = audio.stretch([tone], rate, { speed, method });
    check(y.length === Math.round(tone.length / speed), `${method} ${speed}x length ${y.length}`);
    const mid = y.subarray(y.length / 4, y.length / 4 + 4096);
    const f = peakHz(mid, rate, 400, 480);
    check(Math.abs(f - 440) < 1, `${method} ${speed}x pitch ${f.toFixed(2)}`);
  }
  // Pitch shift up a fifth, same length.
  const [p] = audio.stretch([tone], rate, { speed: 1, pitch: 1.5, method });
  check(p.length === tone.length, `${method} pitch shift length`);
  const f = peakHz(p.subarray(20000, 24096), rate, 600, 720);
  check(Math.abs(f - 660) < 1.5, `${method} pitch shift ${f.toFixed(2)}`);
}

// Streaming in odd chunks (planar) and interleaved I/O give the same samples as one call.
{
  const l = sine(300, 0.4, 1.3), r = sine(500, 0.2, 1.3);
  const [ol, or] = audio.stretch([l, r], rate, { speed: 1.25 });
  const s = audio.stretcher({ channels: 2, sampleRate: rate, speed: 1.25 });
  const got = [[], []];
  for (let i = 0, step = 777; i < l.length; i += step, step = (step * 3) % 9001 + 1) {
    const out = s.push([l.subarray(i, i + step), r.subarray(i, i + step)]);
    got[0].push(...out[0]); got[1].push(...out[1]);
  }
  const tail = s.flush();
  got[0].push(...tail[0]); got[1].push(...tail[1]);
  s.free();
  check(got[0].length === ol.length && got[0].every((v, i) => v === ol[i]) && got[1].every((v, i) => v === or[i]), "streaming = one call");
  const inter = new Float32Array(2 * l.length);
  for (let i = 0; i < l.length; i++) { inter[2 * i] = l[i]; inter[2 * i + 1] = r[i]; }
  const t = audio.stretcher({ channels: 2, sampleRate: rate, speed: 1.25 });
  const a = t.push(inter, { interleaved: true });
  const b = t.flush({ interleaved: true });
  t.free();
  const joined = new Float32Array(a.length + b.length); joined.set(a); joined.set(b, a.length);
  check(joined.length === 2 * ol.length && ol.every((v, i) => v === joined[2 * i]) && or.every((v, i) => v === joined[2 * i + 1]), "interleaved = planar");
}

// Loudness: EBU Tech 3341 case 1 (stereo 1 kHz at -23 dBFS reads -23 LUFS) and a true peak.
{
  const x = sine(1000, 10 ** (-23 / 20), 20, 48000);
  const m = audio.loudness([x, x], 48000);
  check(Math.abs(m.integrated + 23) < 0.1, `integrated ${m.integrated}`);
  check(Math.abs(m.shortTermMax + 23) < 0.1 && Math.abs(m.momentaryMax + 23) < 0.1, "momentary/short-term");
  check(m.momentary.length === 200 && m.shortTerm.length === 200, `series ${m.momentary.length}`);
  const q = Float32Array.from({ length: 48000 }, (_, i) => 0.5 * Math.sin((2 * Math.PI * 12000 * i) / 48000 + Math.PI / 4));
  const t = audio.loudness([q], 48000);
  check(Math.abs(t.truePeak + 6.02) < 0.1 && t.samplePeak < -9, `true peak ${t.truePeak} sample ${t.samplePeak}`);
  const z = audio.loudness([new Float32Array(48000)], 48000);
  check(z.integrated === -Infinity && z.truePeak === -Infinity, "silence is -Infinity");
}

// Normalisation to -14 LUFS under -1 dBTP.
{
  const x = sine(220, 0.05, 8);
  const r = audio.normalize([x, x], rate, { target: -14, ceiling: -1 });
  const after = audio.loudness(r.channels, rate);
  check(Math.abs(after.integrated + 14) < 0.15, `normalised to ${after.integrated}`);
  check(after.truePeak <= -0.95, `true peak after ${after.truePeak}`);
  check(r.channels[0].length === x.length, "normalised length");
}

// Resample, fade, peaks.
{
  const x = sine(1000, 0.5, 1);
  const [y] = audio.resample([x], 44100, 48000);
  check(y.length === 48000, `resampled length ${y.length}`);
  const f = peakHz(y.subarray(10000, 18192), 48000, 990, 1010);
  check(Math.abs(f - 1000) < 0.5, `resampled pitch ${f}`);
  const [faded] = audio.fade([new Float32Array(44100).fill(1)], rate, { fadeIn: 0.1, fadeOut: 0.2, shape: "equalPower" });
  check(faded[0] < 0.01 && faded[22050] === 1 && faded[44099] < 0.01, "fades");
  const levels = audio.peaks([x], { binSize: 256 });
  check(levels[0].binSize === 256 && levels[0].channels[0].length === 2 * Math.ceil(44100 / 256), "peak pyramid level 0");
  check(levels.at(-1).channels[0].length === 2 && Math.abs(levels.at(-1).channels[0][1] - 0.5) < 1e-3, "peak pyramid top");
  const [fixed] = audio.peaks([x], { bins: 100 });
  check(fixed.length === 200, "fixed bins");
}

// Silence detection: tone, 1 s of near-silence, tone; a short gap is ignored.
{
  const t = sine(300, 0.5, 0.5);
  const quiet = (secs) => Float32Array.from({ length: Math.round(secs * rate) }, (_, i) => 0.0005 * Math.sin(i));
  const parts = [t, quiet(1), t, quiet(0.2), t];
  const x = new Float32Array(parts.reduce((n, p) => n + p.length, 0));
  parts.reduce((at, p) => (x.set(p, at), at + p.length), 0);
  const spans = audio.silences([x, x], rate, { threshold: -40, minLength: 0.5, padding: 0.1 });
  check(spans.length === 1, `silences ${JSON.stringify(spans)}`);
  const [a, b] = spans[0] ?? [0, 0];
  check(Math.abs(a / rate - 0.6) < 0.015 && Math.abs(b / rate - 1.4) < 0.015, `silence span ${a / rate}-${b / rate}`);
  const lv = audio.levels([x], rate);
  check(lv.length === Math.ceil(x.length / 441) && lv[10] > -10 && lv[80] < -60, "levels");
  const again = audio.findSilences(lv, { hop: 441, frames: x.length, threshold: -40, minLength: 0.1 * rate });
  check(again.length === 2, `short gaps found with a shorter minimum: ${again.length}`);
}

// Denoise: a tone in noise, profile from noise alone; SNR improves, length kept.
{
  let s = 12345;
  const rnd = () => ((s = (s * 1103515245 + 12345) >>> 0) / 2 ** 32 - 0.5);
  const n = rate * 2;
  const clean = sine(1000, 0.3, 2);
  const noisy = Float32Array.from(clean, (v) => v + 0.1 * rnd());
  const profile = Float32Array.from({ length: rate / 2 }, () => 0.1 * rnd());
  const [y] = audio.denoise([noisy], rate, { noise: [profile], reduction: 24 });
  check(y.length === n, `denoised length ${y.length}`);
  const snr = (z) => {
    let p = 0, e = 0;
    for (let i = 4096; i < n - 4096; i++) { p += clean[i] ** 2; e += (z[i] - clean[i]) ** 2; }
    return 10 * Math.log10(p / e);
  };
  check(snr(y) > snr(noisy) + 10, `denoise SNR ${snr(noisy).toFixed(1)} -> ${snr(y).toFixed(1)}`);
  // A [start, end) range of the input as the profile works too.
  const withHead = new Float32Array(n + rate / 2);
  withHead.set(profile);
  withHead.set(noisy, rate / 2);
  const [z] = audio.denoise([withHead], rate, { noise: [0, rate / 2], reduction: 24 });
  check(snr(z.subarray(rate / 2)) > snr(noisy) + 10, "denoise with a range profile");
  let refused = false;
  try { audio.denoise([noisy], rate, {}); } catch { refused = true; }
  check(refused, "denoise needs a profile");
}

// Spectral edits: a box removes a 19 kHz tone inside it, nothing else
// moves, samples out of reach are the input's, and a range is that part of
// the whole.
{
  const n = rate * 3;
  const mix = (ph) => Float32Array.from({ length: n }, (_, i) => 0.3 * Math.sin((2 * Math.PI * 440 * i) / rate + ph) + 0.1 * Math.sin((2 * Math.PI * 19000 * i) / rate));
  const x = [mix(0), mix(1)];
  const box = { fromFrame: rate, toFrame: 2 * rate, loHz: 18000, hiHz: 20000, gainDb: -120, feather: 0.1 };
  const y = audio.spectralMask(x, rate, [box]);
  const span = audio.spectralSpan(n, rate, [box]);
  check(span && span[0] > 0.9 * rate && span[1] < 2.1 * rate, `spectral span ${span}`);
  const same = (a, b) => a.length === b.length && a.every((v, i) => Object.is(v, b[i]));
  check(same(y[0].subarray(0, span[0]), x[0].subarray(0, span[0])) && same(y[1].subarray(span[1]), x[1].subarray(span[1])), "spectral mask leaves the rest bit for bit");
  const amp = (v, hz) => {
    let re = 0, im = 0;
    for (let i = 0; i < v.length; i++) { const a = (2 * Math.PI * hz * i) / rate; re += v[i] * Math.cos(a); im += v[i] * Math.sin(a); }
    return (2 * Math.hypot(re, im)) / v.length;
  };
  const mid = (v) => v.subarray(1.25 * rate, 1.75 * rate);
  check(20 * Math.log10(amp(mid(x[0]), 19000) / amp(mid(y[0]), 19000)) > 40, "spectral mask removes the tone");
  check(Math.abs(20 * Math.log10(amp(mid(y[1]), 440) / amp(mid(x[1]), 440))) < 0.1, "spectral mask keeps the rest");
  const part = audio.spectralMask(x, rate, [box], { range: [61740, 70560] });
  check(part[0].length === 8820 && same(part[1], y[1].subarray(61740, 70560)), "spectral mask range");
  check(same(audio.spectralMask(x, rate, [])[0], x[0]), "no edits, no change");
  let msg = "";
  try { audio.spectralMask(x, rate, [box], { fftSize: 1000 }); } catch (e) { msg = e.message; }
  check(/FFT size/.test(msg), `bad FFT size: ${msg}`);

  // Spectrograms: a full-scale bin-centred sine reads 0 dB (byte 255); a
  // streamed build equals the whole one; a span recomputed equals the rebuild.
  const hz = (100 * rate) / 2048;
  const s = audio.spectrogram([sine(hz, 1, 1)], rate);
  check(s.bins === 1025 && s.fftSize === 2048 && s.hop === 512, `spectrogram layout ${s.bins} ${s.fftSize} ${s.hop}`);
  check(s.data[(s.columns >> 1) * s.bins + 100] === 255, "full-scale sine reads 0 dB");
  const whole = audio.spectrogram(x, rate, { maxColumns: 100 });
  const b = audio.spectrogramBuilder({ channels: 2, sampleRate: rate, expectedFrames: n, maxColumns: 100 });
  for (let i = 0; i < n; i += 7777) b.push([x[0].subarray(i, i + 7777), x[1].subarray(i, i + 7777)]);
  const streamed = b.result();
  check(streamed.columns === whole.columns && same(streamed.data, whole.data), "spectrogram streaming");
  const after = audio.spectrogram(y, rate, { maxColumns: 100 });
  const patch = b.columns(y, span[0], span[1]);
  check(patch.columns > 0 && same(patch.data, after.data.subarray(patch.firstColumn * after.bins, (patch.firstColumn + patch.columns) * after.bins)), "spectrogram columns patch");
  check(!same(patch.data, whole.data.subarray(patch.firstColumn * whole.bins, (patch.firstColumn + patch.columns) * whole.bins)), "the patch shows the edit");
  b.free();
}

// Errors are exceptions with a message, and the module keeps working.
for (const bad of [{ speed: 5 }, { speed: 0 }, { pitch: 9 }, { method: "magic" }]) {
  let msg = "";
  try { audio.stretch([tone], rate, bad); } catch (e) { msg = e.message; }
  check(msg.length > 0, `refused ${JSON.stringify(bad)}`);
}
{
  let msg = "";
  try { audio.loudness([tone], 10); } catch (e) { msg = e.message; }
  check(/sample rate/.test(msg), `bad rate: ${msg}`);
  const s = audio.stretcher({ channels: 1, sampleRate: rate, speed: 2 });
  s.flush();
  let ended = false;
  try { s.flush(); } catch { ended = true; }
  check(ended, "no input after the end");
  s.free();
}

// Speed: three minutes of stereo at 1.5x.
{
  const n = rate * 180;
  const l = Float32Array.from({ length: n }, (_, i) => 0.3 * Math.sin((2 * Math.PI * 220 * i) / rate) + 0.1 * Math.sin((2 * Math.PI * 1250 * i) / rate));
  for (const method of ["wsola", "vocoder"]) {
    const t0 = performance.now();
    audio.stretch([l, l], rate, { speed: 1.5, method });
    console.log(`${method}: 3 min stereo at 1.5x in ${(performance.now() - t0).toFixed(0)} ms`);
  }
  const t0 = performance.now();
  audio.normalize([l, l], rate, { target: -14 });
  console.log(`normalize: 3 min stereo in ${(performance.now() - t0).toFixed(0)} ms`);
  const t1 = performance.now();
  audio.denoise([l, l], rate, { noise: [0, rate], reduction: 18 });
  console.log(`denoise: 3 min stereo in ${(performance.now() - t1).toFixed(0)} ms`);
  const t2 = performance.now();
  audio.spectralMask([l, l], rate, [{ fromFrame: 0, toFrame: n, loHz: 18000, hiHz: 20000, gainDb: -120, feather: 0.2 }]);
  console.log(`spectral mask: 3 min stereo in ${(performance.now() - t2).toFixed(0)} ms`);
  const t3 = performance.now();
  audio.spectrogram([l, l], rate);
  console.log(`spectrogram: 3 min stereo in ${(performance.now() - t3).toFixed(0)} ms`);
}

if (failures.length) {
  console.error(`audio smoke test: ${failures.length} failure(s)\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("audio smoke test: ok");
