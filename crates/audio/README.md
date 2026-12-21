# limetools-audio

Audio DSP for the browser, written from scratch in Rust: pitch-preserving
time-stretch (0.25× to 4×) and pitch shift, sample-rate conversion,
ITU-R BS.1770-4 / EBU R128 loudness with true peak, loudness normalisation
with a true-peak limiter, gain, fades, waveform peaks, silence detection,
spectral-gate noise reduction, spectral edits (boxes of time × frequency
removed, turned down or boosted) and spectrograms. Everything
streams (`push` chunks of any size, then `finish`), so an hour-long file
never has to be held twice. No dependencies; `std` only for float maths.
The WebAssembly build and its JavaScript API are in `wasm/audio`.

## What is in it

| module | does | method |
|---|---|---|
| `wsola` | time-stretch, the default | waveform-similarity overlap-add, 40 ms frames, one search for all channels, coarse-to-fine, attack-aware |
| `vocoder` | time-stretch for sustained music | phase vocoder, 93 ms frames, peak-locked phases with group-delay integration, onset phase reset |
| `stretch` | the two behind one `Stretcher`, plus pitch shift | stretch by speed / pitch, then resample by pitch |
| `resample` | sample-rate conversion | polyphase Kaiser-windowed sinc, exact phases for rational ratios, interpolated otherwise |
| `loudness` | BS.1770-4 / R128 meter | K-weighting, 10 ms sub-blocks, two-stage gating, Tech 3342 range, 4× true peak |
| `dynamics` | gain, fades, limiter | look-ahead sliding-minimum limiter on the oversampled true peak |
| `peaks` | waveform min/max | streaming, mipmap pyramid |
| `silence` | silent spans | 10 ms RMS envelope of the loudest channel, runs under a threshold, minimum length, padding next to sound |
| `denoise` | noise reduction | spectral gate: STFT (46 ms Hann, 75 % overlap), per-bin threshold from a noise profile, soft knee, smoothed and held gains, linked channels |
| `spectral` | spectral edits | STFT mask: 40 ms periodic Hann at a quarter hop, raised-cosine feather in time and frequency, only the frames a box touches transformed, a span at a time |
| `spectrogram` | spectrograms | streaming STFT, column-averaged power, one byte a cell (-140 to 0 dB re a full-scale sine), any span of columns recomputed |
| `fft` | for the vocoder, the denoiser, the mask and the spectrogram | Stockham radix-4, split real/imaginary arrays, SIMD128 passes; real frames two to a transform |

### Time-stretch

**WSOLA** (`wsola.rs`) cuts 40 ms Hann frames from the input near where
the speed maps each output frame and shifts each by up to ±12 ms so it
continues the waveform the previous frame left off with. What it does
differently from the usual implementation, each for a measured reason:

- one offset search on the sum of all channels, and every channel cut at
  the same place, so the stereo image cannot wander;
- normalised cross-correlation, so a loud candidate does not beat a
  similar one;
- coarse-to-fine search: the whole ±12 ms at a quarter of the rate on a
  triangle-filtered sum, then the three best refined at full rate (about
  15 times less work, the same choices);
- attack rules when speeding up: an attack in the previous frame's second
  half is completed by continuing that frame exactly, and an attack not yet
  reached is steered into the next frame's second half. Plain WSOLA (and
  FFmpeg's `atempo`) can drop a click entirely at 1.5× or play it twice at
  low weight; with the rules every click of the test comes out whole;
- no drift: frame positions come from their index, and the output is
  exactly round(input / speed) samples (atempo was off by up to 2,896 in
  the comparison below).

**Vocoder** (`vocoder.rs`) keeps each frame's magnitudes and integrates new
phases. Each spectral peak's phase advances by its measured instantaneous
frequency; at an onset (10 dB louder than a hop ago) it restarts from the
analysis phase; the bins around a peak take their phase from it through
the group delay, out to the trough before the next peak (identity phase
locking with phase-gradient integration along frequency, in linear time:
a full heap integration measured the same within 0.2 dB and took twice as
long). The two derivatives come exactly from the reassignment identities
(transforms with the window, its derivative and the time-weighted window),
not from magnitudes. All channels share one phase rotation per bin, taken
from their sum, so inter-channel phase and level are kept.

Which to use: WSOLA measured closer to the input on speech, drums and
full mixes, and is five to ten times faster; the vocoder is better on
sustained tonal material (chords, pads, held notes: no stutter, no level
flutter) and puts less pre-echo before attacks when slowing down. WSOLA
is the default.

### Loudness

The K-weighting biquads are BS.1770-4's 48 kHz coefficients, carried to
other rates through their analog prototypes (inverse bilinear transform at
48 kHz, forward at the target rate, both prewarped at the section's
corner), so 48 kHz is bit-exact and 44.1 kHz is within 0.01 dB of it from
20 Hz to 3 kHz. Mean squares are kept per 10 ms sub-block, so momentary
and short-term loudness are known every 10 ms (the maxima are taken on
that grid); the gating blocks are the 400 ms windows every 100 ms, gated at
-70 LUFS and 10 LU below the abs-gated mean; the loudness range takes the
3 s windows every 100 ms, gated at -70 LUFS and 20 LU, from the 10th to the
95th percentile. Channel weights: 1.0 front, 1.41 surround, 0 LFE (Web
Audio order).

True peak: 4× oversampling below 96 kHz, 2× below 192 kHz, through a
48-tap-per-phase Kaiser sinc flat to 85 % of Nyquist (BS.1770-4's example
filter has 12 taps per phase), plus a parabola through the oversampled
points around each new maximum. Blocks that cannot beat the running
maximum (bounded by the filter's absolute sum) are skipped. Intervals
within the filter's reach of either end are not interpolated (there is
nothing beyond the ends to reconstruct from).

### Limiter and normalisation

`Limiter` applies a gain, then holds the true peak (oversampled, linked
across channels) under a ceiling: each sample's needed gain is
ceiling / peak around it; the applied gain is that need's minimum over the
next 5 ms, released upward exponentially (100 ms), then averaged over
5 ms. An average of values that are each at most the need at the peak is
itself at most that need, so every peak is caught while the gain moves in
straight 5 ms ramps (no clicks). The output is aligned with the input.
Normalisation is the meter, then `normalisation_gain`, then the limiter:
a static gain, unlike FFmpeg's single-pass `loudnorm`, which changes the
dynamics and (in the comparison below) missed a -14 LUFS target by up to
1.7 LU.

### Silence and noise

`silence` keeps one level a window (10 ms by default): the mean square of
each channel, the loudest taken, in dBFS. A run of windows under the
threshold that lasts the minimum length is a silence; it is shrunk by the
padding on each side that touches sound, so word starts and note tails
survive, and leading and trailing silence go entirely. The envelope is a
hundred values a second, so a tool measures once and searches again for
every slider move.

`denoise` learns, per frequency bin, the mean and spread of the noise
profile's level (the bin's power averaged with two neighbours each side,
in dB: on white noise that average spreads about half as much as one bin,
so noise rarely crosses the threshold). The threshold is mean +
sensitivity × spread. Each frame of the signal is measured the same way;
the gain rises from the floor (`-reduction` dB) at the threshold to 1 at
6 dB above it, is averaged over the same neighbours, released over 60 ms,
and linked across channels (the most open channel wins). The frames are
resynthesised with the same window; Hann² at 75 % overlap sums to a
constant, so with no reduction the output equals the input (tested to
1e-4). On a two-tone signal in white noise at 13 dB SNR, 12 dB of
reduction gives 23 dB SNR and 24 dB gives 28 dB; noise alone drops 15 dB
at a 20 dB setting (`tests/denoise.rs`).

### Spectral edits and spectrograms

`spectral` is LimeKit's Audio Studio mask (`studio/audio/spectral.ts`),
which it replaces, with the same maths: a periodic Hann window of about
40 ms (2048 points at 44.1 and 48 kHz) at a quarter hop, where the squared
windows sum to exactly 3/2; each frame's mask is the product, over the
boxes that reach its centre, of 1 + (gain − 1) · wt · wf, with wt and wf
raised-cosine feathers over `feather` · half the box from each edge, in
time and in frequency. Only frames whose centre lies in a box are
transformed (three more each side, so every written sample has its four
frames; runs under eight frames apart merge); frames with a mask of 1 add
back their input in f64, and every sample outside the runs is copied bit
for bit. Two channels go through one complex FFT (the mask is real and
symmetric, so it masks both). `spectral_mask_range` computes only a span,
from only the input around it, identical to that part of the whole
result; `spectral_span` says which span the edits reach.

`spectrogram` is LimeKit's `lib/spectrogram.ts` layout and bytes: FFT
frames every hop (a quarter window; a half once a column averages sixteen
frames), columns of whole hops averaging every frame that starts in them,
capped at 16384 columns, channels' powers averaged, byte 0 at -140 dB and
255 at 0 dB (a full-scale sine in its bin). Frames are transformed two at
a time (both channels of a stereo frame, or consecutive frames of a mono
one), paired within each column, so `columns` recomputes any span of
columns from the audio around it byte for byte the same as a full build.

### Resampler

h(t) = fc · sinc(fc t) · Kaiser(t / T), cut-off and length from Kaiser's
formulas for the preset: "high" 120 dB stopband with a passband to 91 % of
the lower Nyquist, "fast" 90 dB and 85 %. Ratios that reduce to L/M with
L ≤ 4096 (44.1 ⇄ 48 kHz is 160/147) use exact phases; others (pitch-shift
ratios) 1024 phases with linear interpolation. Each phase has unit DC
gain. Output n sits at input position n · in/out (no delay).

## Measured

Tests (`cargo test -p limetools-audio`) and the FFmpeg comparison
(`bench/audio_compare.py`, FFmpeg 8.1 on Linux x86-64, 2026-12-10; the
"real" rows are 30 s excerpts of two full mixes; "speech-like" is a
synthetic voiced signal; flite is synthetic speech).

**EBU conformance** (`tests/ebu.rs`, signals synthesised from Tech 3341 and
3342 at 48 and 44.1 kHz): cases 1-6 (steady, gated, 5.0/5.1) integrated
within ±0.1 LU; case 9 and 13 constructions (periodic signals whose every
3 s / 400 ms window is -23 LUFS) every short-term / momentary value within
±0.1; 3 s and 0.4 s bursts at arbitrary offsets read -23.0 ± 0.1 at their
maximum; true peak of fs/4 sines at 0°, 45°, 60°, 67.5° (-6.02 dBTP) and
the +3.01 dBTP case within ±0.1 dB (the specification allows +0.2/-0.4);
sines from 997 Hz to 18 kHz at 44.1 kHz within ±0.1 dB; Tech 3342 cases
1-4 within ±0.2 LU (allowed ±1).

**Against FFmpeg's ebur128** (`peak=true`) on real files: integrated within
0.04 LU, range within 0.1 LU, true peak within 0.05 dB on music (0.3 dB
lower on synthetic noise bursts, where ebur128's 192 kHz resampling finds
more), and 2.5 to 24 times faster (0.18 s against 0.44 s for 3 minutes of
stereo, natively).

**Normalisation to -14 LUFS / -1 dBTP**, measured afterwards by ebur128:

| file | ours: I / TP | loudnorm (single pass): I / TP | ours, s | loudnorm, s |
|---|--:|--:|--:|--:|
| full mix A (3 min) | -14.0 / -2.6 | -12.3 / -1.0 | 0.51 | 3.52 |
| full mix B (30 s) | -14.0 / -1.0 | -12.9 / -0.7 | 0.07 | 0.62 |
| flite speech | -14.8 / -1.0 | -15.0 / -1.0 | 0.03 | 0.36 |

(Speech and drums with a crest factor over 13 dB cannot reach -14 LUFS
under -1 dBTP without compression; ours then stops where the limiter
would have to squash, loudnorm compresses.)

**Time-stretch**, time-warped log-spectral distance (each output frame
against the input frame at the matching time, dB over bins within 60 dB of
the frame's peak; lower is closer to the input), mean over 7 inputs × 5
speeds (0.5, 0.75, 1.25, 1.5, 2×):

| | WSOLA (ours) | vocoder (ours) | FFmpeg atempo | FFmpeg rubberband (R2) |
|---|--:|--:|--:|--:|
| mean distance, dB | **4.39** | 5.20 | 4.94 | 5.67 |
| full mix A at 0.75× / 1.5× | 3.99 / 5.87 | 4.87 / 6.00 | 4.16 / 5.74 | 6.34 / 6.76 |
| full mix B at 0.75× / 1.5× | 4.21 / 6.02 | 4.93 / 6.46 | 4.62 / 6.30 | 5.68 / 6.16 |
| drums at 0.75× / 1.5× | 2.07 / 2.79 | 4.53 / 5.76 | 2.93 / 3.43 | 4.16 / 6.27 |
| chord at 0.5× / 2× | 3.58 / 5.16 | **2.71 / 2.80** | 3.75 / 5.48 | 3.38 / 5.47 |
| pitch error, 440 Hz tone, all speeds | < 0.01 cent | < 0.01 cent | up to 0.41 | up to 27.5 |
| length error, samples, worst | 0 | 0 | 2,896 | 0 |
| stereo side/mid change on full mixes, dB, worst | 0.55 | 1.63 | 0.67 | 1.76 |
| time, 30 s stereo at 1.5× (native) | 0.016 s | 0.089 s | 0.19 s | 0.54 s |

Every click of `tests/stretch.rs`'s click track (0.8 peak) comes out of
WSOLA at full height at 0.5×, 0.75×, 1.5× and 2×; the vocoder keeps every
click at a softer 0.19 to 0.5 (its 93 ms frame). Pre-echo before drum hits
when slowing to 0.75×: vocoder -8.2 dB, atempo -9.0, WSOLA -3.6,
rubberband -3.1 (the one metric where WSOLA is behind; it doubles attacks
slightly when slowing down).

The distance measure favours methods that keep the input's waveform
(WSOLA, atempo) over those that rebuild phases (vocoders, Rubber Band), so
it says nothing about how a listener would rank them; it is reported
because it is reproducible. The FFmpeg runs time the whole command
(decoding a WAV included); ours time the processing.

**Resampler** (a 20 Hz to 20 kHz sweep at 44.1 kHz, against the ideal
sweep at the new rate, up to 90 % of the lower Nyquist):

| | to 48 kHz: SNR | to 22.05 kHz: SNR / worst alias |
|---|--:|--:|
| ours, high | 137.0 dB | 136.3 / -125.1 dB |
| ours, fast | 65.8 | 45.1 / -93.7 (its passband ends at 85 %) |
| FFmpeg swresample, default | 62.7 | 45.0 / -14.2 |
| FFmpeg soxr, precision 28 | 90.2 | 153.6 / -155.9 |

Every test signal (`tests/resample.rs`) from 1 % to 90 % of the lower
Nyquist resamples with more than 100 dB SNR, and tones between the new and
old Nyquist leave less than -110 dB.

Spectral edits and spectrograms against an f64 port of the TypeScript
they replace (`tests/spectral.rs`) and against the TypeScript itself in
node (`wasm/audio/bench-spectral.mjs`, 4 min of stereo): the mask differs
by 1.5e-8 RMS (2e-8 against the f64 port) and is bit-identical outside
the span the edits reach; a box removes a 19 kHz tone by more than 40 dB
(about 180) and moves the tones beside it and the tone outside it by under
0.1 dB; a -20 dB box feathered to its centre reads -20 dB there and the
raised cosine's half way (-5.2 dB) a quarter of the way in. Spectrogram
cells match the TypeScript's in all but 0.04 % (one step, where f32 and
f64 round either side of a byte's edge); a full-scale bin-centred sine
reads byte 255.

## Limits (0.3.0)

- No formant preservation for pitch shift (voices shifted far sound
  chipmunk-like or deep, as with atempo + asetrate).
- WSOLA doubles attacks a little when slowing down (see above); the
  vocoder softens them.
- The meter's channel weights assume Web Audio channel order; 7.1 and
  other layouts weigh every channel 1.0 unless `set_weights` is used.
- The denoiser is for steady noise (hiss, hum, fans) learnt from a
  profile; it does not track noise that changes, and strong settings
  leave some "musical" blips and dull quiet consonants.
- The spectral mask transforms a mono signal with an empty partner, so
  mono costs what stereo does.
- No dual-mono option for mono loudness (BS.1770 counts mono once, as
  ebur128 does by default).

## Testing

```
cargo test -p limetools-audio            # unit, EBU, resampler, stretch, dynamics, silence, denoise, spectral
cargo run --release -p limetools-audio --example speed
cargo build --profile bench -p limetools-audio --example audiotool
python3 bench/audio_compare.py stretch [extra.wav ...]   # needs numpy and ffmpeg
python3 bench/audio_compare.py loudness [file.wav ...]
python3 bench/audio_compare.py resample
```

## Credits

No code was taken from these; they were studied for their approaches:

- **SoundTouch** (Olli Parviainen, LGPL-2.1): WSOLA's sequence, seek and
  overlap lengths and their dependence on tempo.
- **FFmpeg** `atempo` (Pavel Koshevoy), `ebur128`, `loudnorm` (Kyle
  Swanson), `alimiter` and swresample (LGPL-2.1+): the reference
  implementations every number above is compared with.
- **Rubber Band** (Chris Cannam, GPL-2.0+): channel handling in the
  vocoder and the idea of resetting phases at onsets.
- **libebur128** (Jan Kokemüller, MIT): gating and range computations to
  compare against; the decision to skip true-peak interpolation at the
  stream's end.
- **librosa** (ISC): the phase vocoder's reference structure.
- **libsamplerate** and **soxr**: resampler quality presets.
- Papers: Verhelst & Roelands (WSOLA, 1993); Laroche & Dolson (phase
  locking, 1999); Průša & Holighaus ("Phase vocoder done right", 2017, and
  real-time PGHI); Auger & Flandrin (reassignment); Driedger & Müller (TSM
  review, 2016); J. O. Smith, "Digital Audio Resampling"; Kaiser's window
  design formulas; Geraint Luff's look-ahead limiter construction.
- Standards: ITU-R BS.1770-4 (its K-weighting coefficients are used as
  given), EBU R128, Tech 3341 and Tech 3342 (their test signals are
  synthesised from their descriptions).
