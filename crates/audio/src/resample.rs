//! Sample-rate conversion: a polyphase windowed-sinc (Kaiser) resampler,
//! streaming, any ratio.
//!
//! The kernel is h(t) = fc sinc(fc t) w(t / T), with fc the cut-off as a
//! fraction of the input's Nyquist frequency (scaled down when the rate
//! goes down, so nothing above the new Nyquist folds back), w a Kaiser
//! window whose β and length T come from Kaiser's design formulas for the
//! quality's stopband attenuation and transition band. It is tabulated as
//! a polyphase bank:
//!
//! - when the ratio reduces to L/M with L ≤ 4096 (44.1 ⇄ 48 kHz is
//!   160/147), one phase per output position: every output sample is one
//!   dot product with an exact kernel;
//! - otherwise (pitch-shift ratios like 2^(1/12)), 1024 phases per input
//!   sample with linear interpolation between neighbouring phases, whose
//!   error stays below the stopband.
//!
//! Each phase is normalised to unit DC gain. The output is aligned to the
//! input (output n sits at input position n · in/out, no delay), and
//! `finish` writes exactly round(input length · out/in) samples in all.
//!
//! Studied: Julius O. Smith's "Digital Audio Resampling" (the bandlimited
//! interpolation tables), libsamplerate's and soxr's quality presets, and
//! FFmpeg's swresample (Kaiser β 9, 32 taps, 1024 phases by default). The
//! "high" preset here is longer and deeper than swresample's default.

use crate::window::{bessel_i0, dot, kaiser, kaiser_beta, sinc};

/// Resampler quality presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// About 90 dB stopband, passband to 85% of the lower Nyquist.
    Fast,
    /// About 120 dB stopband, passband to 91% of the lower Nyquist.
    High,
}

impl Quality {
    fn params(self) -> (f64, f64, usize) {
        // (attenuation dB, passband edge, interpolated phases)
        match self {
            Quality::Fast => (90.0, 0.85, 256),
            Quality::High => (120.0, 0.91, 1024),
        }
    }
}

pub struct Resampler {
    ch: usize,
    step: f64,
    half: usize,
    taps: usize,
    phases: usize,
    exact: Option<(u64, u64)>,
    table: Vec<f32>,
    buf: Vec<Vec<f32>>,
    /// Absolute input index of buf[_][0].
    base: i64,
    /// Next output: input position i + r / L (exact) or i + frac.
    i: i64,
    r: u64,
    frac: f64,
    out_count: u64,
    in_count: u64,
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

impl Resampler {
    /// A resampler from `from` Hz to `to` Hz (any positive rates; the ratio
    /// is what matters), for `channels` channels.
    pub fn new(channels: usize, from: f64, to: f64, quality: Quality) -> Resampler {
        let step = from / to;
        let (atten, pass, interp_phases) = quality.params();
        let scale = (1.0 / step).min(1.0);
        let fc = (pass + 1.0) / 2.0 * scale;
        let delta = 1.0 - pass;
        let n_low = (atten - 7.95) / (2.285 * std::f64::consts::PI * delta);
        let t = n_low / 2.0 / scale;
        let half = t.ceil() as usize + 1;
        let taps = 2 * half;
        let beta = kaiser_beta(atten);
        let i0b = bessel_i0(beta);

        // Exact polyphase when the ratio is a small fraction of integers.
        let exact = if from.fract() == 0.0 && to.fract() == 0.0 && from > 0.0 && to > 0.0 {
            let (f, o) = (from as u64, to as u64);
            let g = gcd(f, o);
            let (m, l) = (f / g, o / g);
            if l <= 4096 && l as usize * taps <= 1 << 21 {
                Some((m, l))
            } else {
                None
            }
        } else {
            None
        };
        let phases = match exact {
            Some((_, l)) => l as usize,
            None => interp_phases,
        };
        let rows = phases + 1;
        let mut table = vec![0.0f32; rows * taps];
        for p in 0..rows {
            let frac = p as f64 / phases as f64;
            let row = &mut table[p * taps..(p + 1) * taps];
            let mut sum = 0.0;
            let mut vals = vec![0.0f64; taps];
            for (k, v) in vals.iter_mut().enumerate() {
                let x = frac + half as f64 - 1.0 - k as f64;
                *v = fc * sinc(fc * x) * kaiser(x / t, beta, i0b);
                sum += *v;
            }
            for (k, v) in vals.iter().enumerate() {
                row[k] = (v / sum) as f32;
            }
        }
        Resampler {
            ch: channels,
            step,
            half,
            taps,
            phases,
            exact,
            table,
            buf: (0..channels).map(|_| vec![0.0; half - 1]).collect(),
            base: -(half as i64 - 1),
            i: 0,
            r: 0,
            frac: 0.0,
            out_count: 0,
            in_count: 0,
        }
    }

    pub fn channels(&self) -> usize {
        self.ch
    }

    /// Input samples per output sample.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// Output samples for a whole input of `n` samples.
    pub fn output_len(&self, n: u64) -> u64 {
        (n as f64 / self.step).round() as u64
    }

    /// Appends the input (one slice per channel, equal lengths) and writes
    /// every output sample that is now complete to `out`.
    pub fn push(&mut self, input: &[&[f32]], out: &mut [Vec<f32>]) {
        let n = input.first().map_or(0, |c| c.len());
        for (b, x) in self.buf.iter_mut().zip(input) {
            b.extend_from_slice(&x[..n]);
        }
        self.in_count += n as u64;
        self.run(u64::MAX, out);
    }

    /// Flushes: pads with silence and writes the rest of the output, so the
    /// total is exactly `output_len(input length)`.
    pub fn finish(&mut self, out: &mut [Vec<f32>]) {
        let total = self.output_len(self.in_count);
        while self.out_count < total {
            for b in &mut self.buf {
                b.extend(std::iter::repeat_n(0.0, self.taps + 64));
            }
            self.run(total, out);
        }
    }

    fn run(&mut self, limit: u64, out: &mut [Vec<f32>]) {
        let len = self.buf[0].len() as i64;
        let taps = self.taps;
        let h = self.half as i64;
        while self.out_count < limit && self.i + h < self.base + len {
            let start = (self.i - h + 1 - self.base) as usize;
            match self.exact {
                Some((m, l)) => {
                    let row = &self.table[self.r as usize * taps..(self.r as usize + 1) * taps];
                    for (o, b) in out.iter_mut().zip(&self.buf) {
                        o.push(dot(&b[start..start + taps], row));
                    }
                    self.r += m;
                    self.i += (self.r / l) as i64;
                    self.r %= l;
                }
                None => {
                    let fp = self.frac * self.phases as f64;
                    let p = (fp as usize).min(self.phases - 1);
                    let w = (fp - p as f64) as f32;
                    let r0 = &self.table[p * taps..(p + 1) * taps];
                    let r1 = &self.table[(p + 1) * taps..(p + 2) * taps];
                    for (o, b) in out.iter_mut().zip(&self.buf) {
                        let x = &b[start..start + taps];
                        let a = dot(x, r0);
                        let c = dot(x, r1);
                        o.push(a + w * (c - a));
                    }
                    self.frac += self.step;
                    let whole = self.frac.floor();
                    self.i += whole as i64;
                    self.frac -= whole;
                }
            }
            self.out_count += 1;
        }
        // Drop what no later output needs.
        let keep_from = self.i - h + 1 - self.base;
        if keep_from > 4096 && keep_from as usize >= self.buf[0].len() / 2 {
            let k = keep_from as usize;
            for b in &mut self.buf {
                b.drain(..k);
            }
            self.base += k as i64;
        }
    }
}

/// Resamples whole channels at once.
pub fn resample(input: &[&[f32]], from: f64, to: f64, quality: Quality) -> Vec<Vec<f32>> {
    let mut r = Resampler::new(input.len(), from, to, quality);
    let n = input.first().map_or(0, |c| c.len());
    let mut out: Vec<Vec<f32>> = (0..input.len())
        .map(|_| Vec::with_capacity(r.output_len(n as u64) as usize))
        .collect();
    r.push(input, &mut out);
    r.finish(&mut out);
    out
}
