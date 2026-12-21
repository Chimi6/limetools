//! Spectral edits and spectrograms: against a plain f64 reference written
//! the way LimeKit's TypeScript does it (`studio/audio/spectral.ts`,
//! `lib/spectrogram.ts`), and on what they should do to tones.

mod common;

use audio::spectral::{
    SpectralEdit, box_gain, default_fft_size, feather_weight, spectral_mask, spectral_mask_range,
    spectral_span, weighted_gain,
};
use audio::spectrogram::{Layout, SpectrogramBuilder, columns, columns_touched, db_cell};
use common::{noise, sine};
use std::f64::consts::PI;

const RATE: f64 = 44100.0;

// ---- the reference: f64 throughout ------------------------------------------------

/// In-place radix-2 complex FFT, f64; `inv` for the backward transform
/// (unscaled).
fn fft64(re: &mut [f64], im: &mut [f64], inv: bool) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let sign = if inv { 1.0 } else { -1.0 };
    let mut len = 2;
    while len <= n {
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let a = sign * 2.0 * PI * k as f64 / len as f64;
                let (wr, wi) = (a.cos(), a.sin());
                let (p, q) = (start + k, start + k + len / 2);
                let xr = re[q] * wr - im[q] * wi;
                let xi = re[q] * wi + im[q] * wr;
                re[q] = re[p] - xr;
                im[q] = im[p] - xi;
                re[p] += xr;
                im[p] += xi;
            }
        }
        len *= 2;
    }
}

fn hann32(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()) as f32)
        .collect()
}

/// `applySpectralEdits` from spectral.ts, line by line, in f64.
fn reference_mask(channels: &[Vec<f32>], rate: f64, edits: &[SpectralEdit]) -> Vec<Vec<f32>> {
    let mut out: Vec<Vec<f32>> = channels.to_vec();
    let len = channels[0].len();
    let n = default_fft_size(rate);
    let hop = n / 4;
    let nyq = rate / 2.0;
    struct B {
        s0: f64,
        s1: f64,
        lo: f64,
        hi: f64,
        gain: f64,
        feather: f64,
    }
    let boxes: Vec<B> = edits
        .iter()
        .filter(|e| e.on && box_gain(e.gain_db) != 1.0 && e.hi_hz > e.lo_hz && e.lo_hz < nyq)
        .map(|e| B {
            s0: e.from_frame,
            s1: e.to_frame,
            lo: e.lo_hz,
            hi: e.hi_hz.min(nyq),
            gain: box_gain(e.gain_db),
            feather: e.feather,
        })
        .collect();
    let mut runs: Vec<(i64, i64)> = Vec::new();
    for b in &boxes {
        let ka = ((b.s0 - n as f64 / 2.0) / hop as f64).ceil() as i64;
        let kb = ((b.s1 - n as f64 / 2.0) / hop as f64).floor() as i64;
        if kb >= ka {
            runs.push((ka, kb));
        }
    }
    runs.sort_by_key(|r| r.0);
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for r in runs {
        match merged.last_mut() {
            Some(l) if r.0 <= l.1 + 8 => l.1 = l.1.max(r.1),
            _ => merged.push(r),
        }
    }
    let win = hann32(n);
    let bins = n / 2 + 1;
    let hz = rate / n as f64;
    let h = hop as i64;
    for (ka, kb) in merged {
        let (k0, k1) = (ka - 3, kb + 3);
        let w0 = (ka * h).max(0);
        let w1 = ((kb + 4) * h).min(len as i64);
        if w1 <= w0 {
            continue;
        }
        let base = k0 * h;
        let mut acc = vec![0.0f64; ((k1 - k0) * h) as usize + n];
        for (ch, x) in channels.iter().enumerate() {
            acc.fill(0.0);
            for k in k0..=k1 {
                let s = k * h;
                let mut mask = vec![1.0f64; bins];
                let mut touched = false;
                let c = s as f64 + n as f64 / 2.0;
                for b in &boxes {
                    let wt = feather_weight(c, b.s0, b.s1, b.feather);
                    if wt <= 0.0 {
                        continue;
                    }
                    let lo = (b.lo / hz).floor().max(0.0) as usize;
                    let hi = ((b.hi / hz).ceil() as usize).min(bins - 1);
                    for (i, m) in mask.iter_mut().enumerate().take(hi + 1).skip(lo) {
                        let wf = feather_weight(i as f64 * hz, b.lo, b.hi, b.feather);
                        if wf > 0.0 {
                            *m *= weighted_gain(b.gain, wt * wf);
                            touched = true;
                        }
                    }
                }
                let frame: Vec<f64> = (0..n)
                    .map(|i| {
                        let t = s + i as i64;
                        if t >= 0 && (t as usize) < len {
                            x[t as usize] as f64 * win[i] as f64
                        } else {
                            0.0
                        }
                    })
                    .collect();
                let o = (s - base) as usize;
                if touched {
                    let mut re = frame.clone();
                    let mut im = vec![0.0; n];
                    fft64(&mut re, &mut im, false);
                    for i in 0..bins {
                        re[i] *= mask[i];
                        im[i] *= mask[i];
                    }
                    for i in 1..n / 2 {
                        re[n - i] = re[i];
                        im[n - i] = -im[i];
                    }
                    im[0] = 0.0;
                    im[n / 2] = 0.0;
                    fft64(&mut re, &mut im, true);
                    for i in 0..n {
                        acc[o + i] += re[i] / n as f64 * win[i] as f64;
                    }
                } else {
                    for i in 0..n {
                        acc[o + i] += frame[i] * win[i] as f64;
                    }
                }
            }
            for t in w0..w1 {
                out[ch][t as usize] = (acc[(t - base) as usize] / 1.5) as f32;
            }
        }
    }
    out
}

/// `SpectrogramBuilder` from spectrogram.ts, in f64, on whole channels.
fn reference_spectrogram(channels: &[Vec<f32>], layout: &Layout) -> Vec<u8> {
    let n = layout.fft_size;
    let bins = n / 2 + 1;
    let total = channels[0].len();
    let win = hann32(n);
    let reference = (n as f64 / 4.0).powi(2) * channels.len() as f64;
    let columns = layout.columns_for(total as u64);
    let mut data = vec![0u8; columns * bins];
    let mut acc = vec![0.0f64; bins];
    let mut frames = 0;
    let mut column = 0;
    let flush = |acc: &mut [f64], frames: usize, column: usize, data: &mut [u8]| {
        let scale = 1.0 / (frames as f64 * reference);
        for k in 0..bins {
            let p = acc[k] * scale;
            data[column * bins + k] = if p > 0.0 {
                db_cell(10.0 * p.log10())
            } else {
                0
            };
            acc[k] = 0.0;
        }
    };
    let mut s = 0;
    while s < total {
        let c = s / layout.frames_per_column;
        if c != column && frames > 0 {
            flush(&mut acc, frames, column, &mut data);
            frames = 0;
        }
        column = c;
        for x in channels {
            let mut re: Vec<f64> = (0..n)
                .map(|i| x.get(s + i).map_or(0.0, |&v| (v * win[i]) as f64))
                .collect();
            let mut im = vec![0.0; n];
            fft64(&mut re, &mut im, false);
            for k in 0..bins {
                acc[k] += (re[k] * re[k] + im[k] * im[k]) as f32 as f64;
            }
        }
        frames += 1;
        s += layout.hop;
    }
    if frames > 0 {
        flush(&mut acc, frames, column, &mut data);
    }
    data
}

// ---- helpers -----------------------------------------------------------------------

fn edit(from_s: f64, to_s: f64, lo: f64, hi: f64, gain_db: f64, feather: f64) -> SpectralEdit {
    SpectralEdit {
        from_frame: from_s * RATE,
        to_frame: to_s * RATE,
        lo_hz: lo,
        hi_hz: hi,
        gain_db,
        feather,
        on: true,
    }
}

fn views(c: &[Vec<f32>]) -> Vec<&[f32]> {
    c.iter().map(|v| &v[..]).collect()
}

/// Amplitude of the `hz` component of `x[a..b]` (a Hann-windowed DFT bin,
/// scaled so a unit sine reads 1).
fn tone(x: &[f32], a: usize, b: usize, hz: f64) -> f64 {
    let n = b - a;
    let (mut re, mut im, mut wsum) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos();
        let ph = 2.0 * PI * hz * (a + i) as f64 / RATE;
        re += x[a + i] as f64 * w * ph.cos();
        im += x[a + i] as f64 * w * ph.sin();
        wsum += w;
    }
    2.0 * (re * re + im * im).sqrt() / wsum
}

fn db(x: f64) -> f64 {
    20.0 * x.log10()
}

fn rms_diff(a: &[f32], b: &[f32]) -> f64 {
    let s: f64 = a.iter().zip(b).map(|(x, y)| ((x - y) as f64).powi(2)).sum();
    (s / a.len() as f64).sqrt()
}

fn music(secs: f64, seed: u32) -> Vec<f32> {
    let a = sine(RATE, 440.0, 0.3, 0.0, secs);
    let b = sine(RATE, 19000.0, 0.1, 0.3, secs);
    let c = sine(RATE, 3100.0, 0.1, 1.0, secs);
    let w = noise(a.len(), seed);
    a.iter()
        .zip(&b)
        .zip(&c)
        .zip(&w)
        .map(|(((a, b), c), w)| a + b + c + 0.05 * w)
        .collect()
}

// ---- the mask ----------------------------------------------------------------------

#[test]
fn no_edits_is_the_input() {
    let x = vec![music(2.0, 1), music(2.0, 2)];
    let off = SpectralEdit {
        on: false,
        ..edit(0.5, 1.5, 100.0, 5000.0, -120.0, 0.2)
    };
    let unity = edit(0.5, 1.5, 100.0, 5000.0, 0.0, 0.2);
    for edits in [&[][..], &[off], &[unity]] {
        let y = spectral_mask(&views(&x), RATE, edits, None);
        assert_eq!(y, x);
        assert_eq!(spectral_span(x[0].len(), RATE, edits, None), None);
    }
}

#[test]
fn removes_a_tone_in_its_box_only() {
    let secs = 4.0;
    let x = vec![music(secs, 3), music(secs, 4)];
    let e = edit(1.0, 3.0, 18000.0, 20000.0, -120.0, 0.0);
    let y = spectral_mask(&views(&x), RATE, &[e], None);
    let (a, b) = spectral_span(x[0].len(), RATE, &[e], None).unwrap();
    for c in 0..2 {
        // Bit for bit outside the span.
        assert_eq!(x[c][..a], y[c][..a]);
        assert_eq!(x[c][b..], y[c][b..]);
        // Inside the box, the 19 kHz tone is gone.
        let s = |t: f64| (t * RATE) as usize;
        let before = tone(&x[c], s(1.2), s(2.8), 19000.0);
        let after = tone(&y[c], s(1.2), s(2.8), 19000.0);
        eprintln!("19 kHz removed by {:.1} dB", db(before / after));
        assert!(
            db(before / after) > 40.0,
            "removed only {:.1} dB",
            db(before / after)
        );
        // The rest within 0.1 dB: other tones inside, the 19 kHz tone outside.
        for hz in [440.0, 3100.0] {
            let d = db(tone(&y[c], s(1.2), s(2.8), hz) / tone(&x[c], s(1.2), s(2.8), hz));
            assert!(d.abs() < 0.1, "{hz} Hz moved {d:.3} dB");
        }
        for (t0, t1) in [(0.0, 0.9), (3.1, 4.0)] {
            let d = db(tone(&y[c], s(t0), s(t1), 19000.0) / tone(&x[c], s(t0), s(t1), 19000.0));
            assert!(d.abs() < 0.1, "19 kHz outside moved {d:.3} dB");
        }
    }
}

#[test]
fn feather_ramps_the_gain() {
    // A 4 s box at -20 dB, feathered all the way: full strength at its
    // centre, half the change (a factor 0.55) a quarter of the way in.
    let x = vec![sine(RATE, 2000.0, 0.5, 0.0, 6.0)];
    let e = edit(1.0, 5.0, 1000.0, 3000.0, -20.0, 1.0);
    let y = spectral_mask(&views(&x), RATE, &[e], None);
    let s = |t: f64| (t * RATE) as usize;
    let at = |t: f64| db(tone(&y[0], s(t - 0.025), s(t + 0.025), 2000.0) / 0.5);
    // The band's feather: 2 kHz is the band's centre, weight 1.
    assert!((at(3.0) - -20.0).abs() < 0.2, "centre {:.2}", at(3.0));
    let half = db(weighted_gain(box_gain(-20.0), 0.5));
    assert!(
        (at(2.0) - half).abs() < 0.2,
        "quarter {:.2} vs {half:.2}",
        at(2.0)
    );
    assert!(
        (at(4.0) - half).abs() < 0.2,
        "three quarters {:.2}",
        at(4.0)
    );
    assert!(at(0.5).abs() < 0.01);
}

#[test]
fn matches_the_typescript_maths() {
    let x = vec![music(3.0, 5), music(3.0, 6), music(3.0, 7)];
    let edits = [
        edit(0.3, 1.1, 18000.0, 20000.0, -120.0, 0.2),
        edit(0.9, 2.0, 200.0, 700.0, -12.0, 0.5),
        edit(1.95, 2.4, 2500.0, 4000.0, 6.0, 0.0),
        edit(2.8, 3.5, 0.0, 30000.0, -60.0, 1.0),
    ];
    let y = spectral_mask(&views(&x), RATE, &edits, None);
    let r = reference_mask(&x, RATE, &edits);
    for c in 0..x.len() {
        let d = rms_diff(&y[c], &r[c]);
        eprintln!("mask channel {c}: RMS difference from the reference {d:e}");
        assert!(d < 1e-6, "channel {c}: RMS {d:e}");
        let (a, b) = spectral_span(x[0].len(), RATE, &edits, None).unwrap();
        assert_eq!(y[c][..a], r[c][..a]);
        assert_eq!(y[c][b..], r[c][b..]);
    }
}

#[test]
fn a_range_is_that_part_of_the_whole() {
    let x = vec![music(5.0, 8), music(5.0, 9)];
    let total = x[0].len();
    let edits = [
        edit(1.0, 1.5, 18000.0, 20000.0, -120.0, 0.2),
        edit(1.55, 2.0, 300.0, 900.0, -6.0, 0.3),
        edit(3.0, 3.2, 1000.0, 5000.0, 12.0, 0.0),
    ];
    let whole = spectral_mask(&views(&x), RATE, &edits, None);
    let n = default_fft_size(RATE);
    for (start, end) in [
        (0usize, total),
        (44100, 2 * 44100),
        (50_000, 50_001),
        (130_000, 145_000),
        (0, 10),
    ] {
        // Only the input around the range.
        let w0 = start.saturating_sub(n);
        let w1 = (end + n).min(total);
        let win: Vec<&[f32]> = x.iter().map(|c| &c[w0..w1]).collect();
        let part = spectral_mask_range(&win, w0, total, RATE, &edits, None, start, end);
        for c in 0..2 {
            assert_eq!(part[c], whole[c][start..end], "range {start}..{end}");
        }
    }
}

#[test]
fn mono_and_odd_sizes() {
    let x = vec![music(1.0, 10)];
    let e = [edit(0.2, 0.7, 5000.0, 9000.0, -120.0, 0.1)];
    let r = reference_mask(&x, 48000.0, &e);
    let y = spectral_mask(&views(&x), 48000.0, &e, None);
    assert!(rms_diff(&y[0], &r[0]) < 1e-6);
    // A box past the end, a box before 0, a box wider than Nyquist.
    let e = [
        edit(0.9, 2.0, 100.0, 90000.0, -120.0, 0.0),
        edit(-1.0, 0.05, 0.0, 400.0, -120.0, 0.0),
    ];
    let y = spectral_mask(&views(&x), RATE, &e, None);
    let r = reference_mask(&x, RATE, &e);
    assert!(rms_diff(&y[0], &r[0]) < 1e-6);
    assert_eq!(y[0].len(), x[0].len());
}

// ---- the spectrogram ---------------------------------------------------------------

#[test]
fn a_full_scale_sine_reads_zero_db() {
    // A bin-centred sine: bin 100 of 2048 points.
    let hz = 100.0 * RATE / 2048.0;
    let x = vec![sine(RATE, hz, 1.0, 0.0, 1.0)];
    let layout = Layout::new(RATE, x[0].len() as u64, None, None, None);
    let mut b = SpectrogramBuilder::new(1, layout);
    b.push(&views(&x));
    let s = b.finish();
    assert_eq!(s.bins, 1025);
    let mid = s.columns / 2;
    assert_eq!(s.data[mid * s.bins + 100], 255);
    // Far from the tone: Hann's sidelobes are under the floor.
    assert!(s.data[mid * s.bins + 600] < 10);
    // Silence is byte 0.
    let z = vec![vec![0.0f32; 10000]];
    let s = audio::spectrogram::spectrogram(&views(&z), Layout::new(RATE, 10000, None, None, None));
    assert!(s.data.iter().all(|&v| v == 0));
}

#[test]
fn spectrogram_matches_the_reference() {
    for (ch, secs, max) in [
        (2usize, 3.0, 16384usize),
        (1, 2.0, 16384),
        (2, 6.0, 40),
        (3, 1.0, 7),
    ] {
        let x: Vec<Vec<f32>> = (0..ch).map(|c| music(secs, 20 + c as u32)).collect();
        let layout = Layout::new(RATE, x[0].len() as u64, None, None, Some(max));
        let mut b = SpectrogramBuilder::new(ch, layout);
        // In uneven chunks.
        let mut at = 0;
        let mut step = 1000;
        while at < x[0].len() {
            let e = (at + step).min(x[0].len());
            let chunk: Vec<&[f32]> = x.iter().map(|c| &c[at..e]).collect();
            b.push(&chunk);
            at = e;
            step = step * 3 % 7919 + 1;
        }
        let s = b.finish();
        let r = reference_spectrogram(&x, &layout);
        assert_eq!(s.data.len(), r.len());
        let differ = s.data.iter().zip(&r).filter(|(a, b)| a != b).count();
        let worst = s
            .data
            .iter()
            .zip(&r)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        eprintln!(
            "spectrogram {ch} ch, {secs} s: {differ} of {} cells differ, by at most {worst}",
            r.len()
        );
        assert!(worst <= 1, "{ch} ch: a cell {worst} steps off");
        assert!(
            differ * 1000 <= r.len(),
            "{ch} ch: {differ} of {} cells differ",
            r.len()
        );
    }
}

#[test]
fn columns_recomputed_are_the_same() {
    for ch in [1usize, 2] {
        let x: Vec<Vec<f32>> = (0..ch).map(|c| music(4.0, 30 + c as u32)).collect();
        let total = x[0].len() as u64;
        for layout in [
            Layout::new(RATE, total, None, None, None),
            Layout::new(RATE, total, None, None, Some(50)),
            Layout::new(RATE, total, Some(1024), Some(300), Some(1000)),
        ] {
            let whole = audio::spectrogram::spectrogram(&views(&x), layout);
            for (start, end) in [
                (0u64, 10u64),
                (44100, 2 * 44100),
                (total - 5, total),
                (0, total),
            ] {
                let (c0, c1) = columns_touched(&layout, total, start, end);
                assert!(c1 > c0);
                let fpc = layout.frames_per_column as u64;
                let w0 = c0 as u64 * fpc;
                let w1 = (c1 as u64 * fpc + layout.fft_size as u64).min(total);
                let win: Vec<&[f32]> = x.iter().map(|c| &c[w0 as usize..w1 as usize]).collect();
                let part = columns(&layout, &win, w0, total, c0, c1);
                assert_eq!(part, whole.data[c0 * whole.bins..c1 * whole.bins]);
            }
        }
    }
}
