# audio in the browser

`audio.wasm` changes the speed and pitch of recordings, converts sample
rates, measures loudness (EBU R128 / ITU-R BS.1770-4, true peak) and
normalises it under a true-peak ceiling, applies gain and fades, draws
waveform peaks, finds silences and reduces steady background noise, inside
the visitor's browser. Audio never leaves the
machine. It has no dependencies and no JavaScript beyond `audio.js`, the
one small file that moves samples in and out. It is 166 KB (63 KB gzipped),
and stretches three minutes of stereo to 1.5× in about 0.1 s.

It works on decoded samples: let the browser decode the file
(`decodeAudioData`), give the channels to the module, and encode the result
(WAV is a 40-line function; see `index.html`).

## Use it on a page

Put `audio.wasm` and `audio.js` next to your page and:

```html
<script type="module">
  import { AudioEngine } from "./audio.js";
  const audio = await AudioEngine.load(new URL("./audio.wasm", import.meta.url));

  const ctx = new OfflineAudioContext(1, 1, 44100);
  const buffer = await ctx.decodeAudioData(await file.arrayBuffer());
  const channels = Array.from({ length: buffer.numberOfChannels }, (_, c) => buffer.getChannelData(c));

  const faster = audio.stretch(channels, buffer.sampleRate, { speed: 1.5 });          // pitch kept
  const higher = audio.stretch(channels, buffer.sampleRate, { pitch: 2 ** (3 / 12) }); // +3 semitones
  const stats = audio.loudness(channels, buffer.sampleRate);  // { integrated: -9.1, truePeak: 0.4, … }
  const { channels: loud } = audio.normalize(channels, buffer.sampleRate, { target: -14, ceiling: -1 });
</script>
```

Long work belongs in a Web Worker (the calls are synchronous); the module
and `audio.js` work the same there. `index.html` in this folder is a
complete page. It must be served over HTTP(S): browsers refuse to fetch a
module from `file://`.

## API (`audio.js`)

`AudioEngine.load(source)`: `source` is a URL, a `Response`, an
`ArrayBuffer` or a `Uint8Array` of `audio.wasm`. `audio.version` is the
module's version.

Audio is planar: one `Float32Array` per channel, samples in -1..1, as
`AudioBuffer.getChannelData` gives them. Times are in seconds except where
a name says frames.

**Whole signals** (each returns new arrays and leaves the input alone):

- **`stretch(channels, sampleRate, { speed, pitch, method, onProgress })`**:
  `speed` 0.25 to 4 (1.5 is 50 % faster; the output is exactly
  round(length / speed) frames), `pitch` a ratio 0.25 to 4 (2 is an
  octave up; `2 ** (n / 12)` for n semitones), `method` `"wsola"` (default:
  speech, general, fastest) or `"vocoder"` (sustained, tonal music).
- **`resample(channels, from, to, { quality })`**: `quality` `"high"`
  (default, 120 dB) or `"fast"` (90 dB).
- **`loudness(channels, sampleRate)`**: `{ integrated, range, momentaryMax,
  shortTermMax, truePeak, samplePeak, duration, channelTruePeaks,
  momentary, shortTerm }` in LUFS, LU, dBTP and dBFS; `-Infinity` for
  silence; `momentary` and `shortTerm` are `Float32Array`s of the value
  every 100 ms.
- **`normalize(channels, sampleRate, { target = -14, ceiling = -1 })`**:
  `{ channels, gainDb, before }`: measured, the gain that reaches `target`
  LUFS applied, the true peak held under `ceiling` dBTP by the limiter.
- **`limit(channels, sampleRate, { gainDb = 0, ceiling = -1 })`**: a gain,
  then the look-ahead true-peak limiter.
- **`fade(channels, sampleRate, { fadeIn, fadeOut, shape, gainDb })`**:
  `shape` `"linear"`, `"equalPower"`, `"sCurve"`, `"exponential"` or
  `"logarithmic"`.
- **`levels(channels, sampleRate, { hop })`**: a level envelope,
  `Float32Array` of dBFS RMS of the loudest channel per `hop` frames
  (default 10 ms; digital silence reads -150).
- **`findSilences(levels, { hop, frames, threshold = -40, minLength,
  padding })`**: `[[start, end), …]` in frames: runs of the envelope
  quieter than `threshold` dBFS lasting at least `minLength` frames,
  shrunk by `padding` frames on each side next to sound (silence at the
  very start or end is not padded there). Cheap: measure `levels` once and
  search again as settings change.
- **`silences(channels, sampleRate, { threshold, minLength = 0.5, padding
  = 0.1 })`**: both in one call, times in seconds.
- **`denoise(channels, sampleRate, { noise, reduction = 18, sensitivity =
  1.5 })`**: spectral-gate noise reduction. `noise` is the noise profile:
  `[start, end]` frames of `channels` that hold only noise, or channels of
  noise-only audio. `reduction` (dB, 0 to 60) is how far noise is turned
  down; `sensitivity` (0 to 4) is how many deviations above the noise's
  level a sound must be to be kept (lower keeps more). Same length out.
- **`peaks(channels, { bins })`**: exactly `bins` [min, max] pairs per
  channel; **`peaks(channels, { binSize = 256 })`**: a pyramid,
  `[{ binSize, channels: [Float32Array [min, max, …]] }, …]`, each level
  twice as coarse, down to one pair.

All take an `onProgress(fraction)` where it makes sense, and throw a
`RangeError` with a message for arguments out of range.

**Streaming**, for files too long to hold twice or for live chunks:
`audio.stretcher({ channels, sampleRate, speed, pitch, method })`,
`audio.resampler({ channels, from, to, quality })`,
`audio.limiter({ channels, sampleRate, gainDb, ceiling, releaseMs,
lookaheadMs })`, `audio.fader({ channels, frames, fadeIn, fadeOut, shape,
gainDb })` (fades in frames), `audio.meter({ channels, sampleRate })`, `audio.levelMeter({ channels,
hop })`, `audio.denoiser({ channels, sampleRate, reduction, sensitivity })`
and `audio.peakBuilder({ channels, binSize })` return a processor:

- `p.push(chunk, { interleaved, final })`: copies a chunk in (planar, or one
  interleaved `Float32Array` with `interleaved: true`), returns a copy of
  the output so far in the same layout.
- `p.input(frames, { interleaved })` and `p.run(frames, { final,
  interleaved, outputInterleaved })`: the zero-copy path. `input` returns
  views straight into the module's memory (`buffer.copyFromChannel(view, c,
  offset)` writes there), `run` processes them and returns views of the
  output. Views are valid until the next call into the module.
- `p.flush()`: ends the stream, returns what was still held.
- `p.result()` (meter, level meter and peak builder): the measurement,
  the envelope or the pyramid.
- `p.profile(chunk)` (denoiser): noise-only audio for the profile, before
  the first `push`.
- `p.free()`: releases the processor's memory.

A call that traps (out of memory) throws; the engine makes a fresh instance
from the compiled module first, so the next call works, but processors
made before are gone.

## Size and speed

`audio.wasm` 0.2.0: 165,827 bytes, 62,686 gzipped (0.1.0: 147,268 and
55,977). `scripts/check-wasm.sh` holds it to `size-budget` (175,000) in
CI. Denoising three minutes of stereo takes about 1.5 s in node. Built
with SIMD128 (`rustflags`: every current browser has it: Chrome 91,
Firefox 89, Safari 16.4) and `opt-level = 3` (workspace `Cargo.toml`),
chosen by measurement. Three minutes of stereo at 44.1 kHz, best of
three, on a desktop with other work running; node 26 (V8) and headless
Firefox 162 (`bench.html`):

| | Firefox 162 | node: opt 3 + SIMD (shipped) | node: opt "s" + SIMD | node: opt 3, no SIMD |
|---|--:|--:|--:|--:|
| WSOLA 1.5× | **99 ms** | **93** | 448 | 227 |
| WSOLA 0.75× | 183 | 145 | 896 | 395 |
| vocoder 1.5× | 522 | 526 | 745 | 728 |
| vocoder 0.75× | 1,247 | 1,044 | 1,505 | 1,485 |
| pitch +3 semitones (WSOLA + resample) | 754 | 730 | 4,072 | 1,943 |
| loudness (R128 + true peak) | 344 | 276 | 774 | 455 |
| normalise to -14 LUFS / -1 dBTP | 505 | 420 | 976 | 586 |
| resample 44.1 → 48 kHz | 297 | 261 | 1,598 | 727 |
| peaks, 256-sample pyramid | 43 | 34 | 39 | 34 |
| the JavaScript WSOLA spike, 1.5× | 4,189 | 4,150 | | |
| size, brotli | | 47.5 KB | 45.5 KB | |

Opt 3 costs 2 KB brotli over `"s"` and is 1.4 to 6 times faster; SIMD
another 1.4 to 2.8 times. The JavaScript WSOLA spike that motivated the
module (LimeKit's module map, 2026-12) is 42 times slower than the shipped
WSOLA in Firefox. `node wasm/audio/bench.mjs [audio.wasm] [other.wasm]`
prints the node columns; `bench.html` the browser's.

For comparison, the FFmpeg these replace in LimeKit (ffmpeg.wasm 0.12,
single-threaded) is a 10.2 MB download (32 MB of WebAssembly) before it
does anything; LimeKit's STATE.md has its `atempo` and `loudnorm` timings
in the same browser.

What the bytes are: the stretchers, meter, limiter and resampler with
their loops unrolled and vectorised (about 70 % of the code), Rust's
allocator (dlmalloc, 6 KB), float maths for table set-up (sin, cos, pow,
exp: 9 KB), and the standard library's panic formatting (5 KB).

## Build it

```
rustup target add wasm32-unknown-unknown
./scripts/check-wasm.sh audio      # build with wasm/audio/rustflags, smoke test, size budget
node wasm/audio/bench.mjs          # the speed table above (node)
```

The module lands at
`target/wasm32-unknown-unknown/release/limetools_audio_wasm.wasm`.

## How it works

`src/lib.rs` exports C-ABI functions over the module's linear memory:
`stretch_new`, `resample_new`, `meter_new`, `limiter_new`, `fader_new`,
`peaks_new` create processors (handles); `input(h, frames)` returns the
processor's input buffer, `process(h, frames, flags)` runs it (flags:
interleaved in, interleaved out, end of stream), `output(h, c)` /
`output_interleaved(h)` return the output; `meter_result`, `meter_series`,
`peaks_level` read results; `destroy(h)` frees; `error_ptr`/`error_len`
explain a refusal; `version_ptr`/`version_len`. There is no `unsafe` in
it: the host reads and writes memory through the pointers these return.
The DSP is `crates/audio`; its README explains the methods, the
measurements against FFmpeg and the credits.
