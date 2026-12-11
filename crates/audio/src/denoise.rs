//! Noise reduction by spectral gating, streaming.
//!
//! A noise profile is learnt first from a stretch of the recording that is
//! only noise: for each frequency bin, the mean and standard deviation of
//! its level (dB) over the profile's frames. The threshold of a bin is
//! `mean + sensitivity · deviation`. Then the signal is cut into Hann
//! frames (about 46 ms, 75 % overlap); in each, a bin well above its
//! threshold is kept, a bin under it is turned down by `reduction` dB, with
//! a 6 dB soft knee above it. Levels are compared averaged over
//! neighbouring bins, and the gains smoothed the same way (which removes
//! most isolated "musical noise" blips), held for a
//! short release after sound stops (so tails are not chopped), and linked
//! across channels (a bin kept in one is kept in all, so the stereo image
//! cannot flutter). Frames are resynthesised with the same window and
//! overlap-added; the output is aligned with the input and exactly as long.

use crate::fft::Fft;
use std::f64::consts::PI;

/// Bins either side averaged when smoothing the gains across frequency.
const FREQ_SMOOTH: usize = 2;
/// The soft knee above the threshold, dB: a bin at the threshold is
/// turned fully down, one this far above it kept whole.
const KNEE_DB: f32 = 6.0;
/// How long a kept bin takes to fall back to the floor, seconds (to 1/e).
const RELEASE_S: f64 = 0.06;

/// The frame length used at `rate` Hz: the power of two nearest 46 ms.
pub fn frame_len(rate: f64) -> usize {
    let target = (rate * 0.046).max(256.0);
    let p = target.log2().round() as u32;
    (1usize << p).clamp(256, 16384)
}

/// A streaming spectral-gate denoiser. Feed the noise profile with
/// [`profile`](Denoiser::profile) (any number of chunks), then the signal
/// with [`push`](Denoiser::push) and [`finish`](Denoiser::finish).
pub struct Denoiser {
    ch: usize,
    n: usize,
    hop: usize,
    fft: Fft,
    window: Vec<f32>,
    floor: f32,
    sensitivity: f32,
    release: f32,
    // Profile statistics, per channel per bin (dB).
    prof_in: Vec<Vec<f32>>,
    prof_sum: Vec<Vec<f64>>,
    prof_sq: Vec<Vec<f64>>,
    prof_frames: usize,
    /// Per-channel per-bin thresholds (dB), once the profile is frozen.
    thresh: Option<Vec<Vec<f32>>>,
    // Processing.
    inp: Vec<Vec<f32>>,
    ola: Vec<Vec<f32>>,
    held: Vec<f32>,
    skip: usize,
    total_in: u64,
    emitted: u64,
    re: Vec<Vec<f32>>,
    im: Vec<Vec<f32>>,
    gain: Vec<f32>,
    raw: Vec<f32>,
    level: Vec<f32>,
}

/// The level the gate decides on: each bin's power averaged with its
/// neighbours (triangular weights over ±`FREQ_SMOOTH` bins), in dB. The
/// average has a much smaller spread on noise than a single bin, so noise
/// rarely crosses the threshold, while a tone still lifts its bins well
/// clear of it.
fn smoothed_db(re: &[f32], im: &[f32], bins: usize, out: &mut [f32]) {
    for (k, o) in out.iter_mut().enumerate().take(bins) {
        let a = k.saturating_sub(FREQ_SMOOTH);
        let b = (k + FREQ_SMOOTH).min(bins - 1);
        let (mut s, mut w) = (0.0f32, 0.0f32);
        for j in a..=b {
            let wt = (FREQ_SMOOTH + 1 - j.abs_diff(k)) as f32;
            s += (re[j] * re[j] + im[j] * im[j]) * wt;
            w += wt;
        }
        *o = 10.0 * (s / w + 1e-20).log10();
    }
}

impl Denoiser {
    /// `reduction_db` (0 to 60) is how far gated bins are turned down;
    /// `sensitivity` (0 to 4, typically 1.5) is how many deviations above
    /// the noise's mean level a bin must be to count as signal (lower keeps
    /// more of the signal and more noise).
    pub fn new(channels: usize, rate: f64, reduction_db: f64, sensitivity: f64) -> Denoiser {
        let ch = channels.max(1);
        let n = frame_len(rate);
        let hop = n / 4;
        let bins = n / 2 + 1;
        let window = (0..n)
            .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()) as f32)
            .collect();
        let release = (-(hop as f64) / (RELEASE_S * rate)).exp() as f32;
        Denoiser {
            ch,
            n,
            hop,
            fft: Fft::new(n),
            window,
            floor: 10f64.powf(-reduction_db.clamp(0.0, 120.0) / 20.0) as f32,
            sensitivity: sensitivity as f32,
            release,
            prof_in: vec![Vec::new(); ch],
            prof_sum: vec![vec![0.0; bins]; ch],
            prof_sq: vec![vec![0.0; bins]; ch],
            prof_frames: 0,
            thresh: None,
            inp: vec![vec![0.0; n - hop]; ch],
            ola: vec![vec![0.0; n]; ch],
            held: vec![0.0; bins],
            skip: n - hop,
            total_in: 0,
            emitted: 0,
            re: vec![vec![0.0; n]; ch],
            im: vec![vec![0.0; n]; ch],
            gain: vec![0.0; bins],
            raw: vec![0.0; bins],
            level: vec![0.0; bins],
        }
    }

    /// Frames an analysis frame (the frequency resolution).
    pub fn frame(&self) -> usize {
        self.n
    }

    /// Adds noise-only audio to the profile. Ignored once `push` has started.
    pub fn profile(&mut self, chunk: &[&[f32]]) {
        if self.thresh.is_some() {
            return;
        }
        for (b, c) in self.prof_in.iter_mut().zip(chunk) {
            b.extend_from_slice(c);
        }
        while self.prof_in[0].len() >= self.n {
            self.profile_frame();
            for b in &mut self.prof_in {
                b.drain(..self.hop);
            }
        }
    }

    fn profile_frame(&mut self) {
        let n = self.n;
        for c in 0..self.ch {
            let (re, im) = (&mut self.re[c], &mut self.im[c]);
            for i in 0..n {
                re[i] = self.prof_in[c].get(i).copied().unwrap_or(0.0) * self.window[i];
                im[i] = 0.0;
            }
            self.fft.forward(re, im);
            smoothed_db(re, im, n / 2 + 1, &mut self.level);
            for k in 0..=n / 2 {
                let d = self.level[k] as f64;
                self.prof_sum[c][k] += d;
                self.prof_sq[c][k] += d * d;
            }
        }
        self.prof_frames += 1;
    }

    fn freeze(&mut self) {
        if self.thresh.is_some() {
            return;
        }
        if self.prof_frames == 0 && !self.prof_in[0].is_empty() {
            // Shorter than a frame: one zero-padded frame, scaled up to the
            // level a full frame of the same noise would have, with a 3 dB
            // spread assumed (one frame cannot measure one).
            let len = self.prof_in[0].len();
            self.profile_frame();
            let boost = 10.0 * ((self.n as f64) / len as f64).log10();
            for c in 0..self.ch {
                for s in &mut self.prof_sum[c] {
                    *s += boost;
                }
                for (q, s) in self.prof_sq[c].iter_mut().zip(&self.prof_sum[c]) {
                    *q = s * s + 9.0;
                }
            }
        }
        let bins = self.n / 2 + 1;
        let t = (0..self.ch)
            .map(|c| {
                (0..bins)
                    .map(|k| {
                        if self.prof_frames == 0 {
                            // No profile: nothing is gated.
                            return f32::NEG_INFINITY;
                        }
                        let f = self.prof_frames as f64;
                        let mean = self.prof_sum[c][k] / f;
                        let var = (self.prof_sq[c][k] / f - mean * mean).max(0.0);
                        (mean + self.sensitivity as f64 * var.sqrt()) as f32
                    })
                    .collect()
            })
            .collect();
        self.thresh = Some(t);
        self.prof_in = vec![Vec::new(); self.ch];
    }

    fn frame_out(&mut self, out: &mut [Vec<f32>]) {
        let n = self.n;
        let bins = n / 2 + 1;
        let thresh = self.thresh.as_ref().expect("frozen");
        // Analysis, and the raw gate (linked: the most open channel wins).
        self.raw.iter_mut().for_each(|g| *g = 0.0);
        for c in 0..self.ch {
            let (re, im) = (&mut self.re[c], &mut self.im[c]);
            for i in 0..n {
                re[i] = self.inp[c][i] * self.window[i];
                im[i] = 0.0;
            }
            self.fft.forward(re, im);
            smoothed_db(re, im, bins, &mut self.level);
            for k in 0..bins {
                let over = self.level[k] - thresh[c][k];
                let g = (over / KNEE_DB).clamp(0.0, 1.0);
                if g > self.raw[k] {
                    self.raw[k] = g;
                }
            }
        }
        // Smooth across frequency, then hold with a release.
        for k in 0..bins {
            let a = k.saturating_sub(FREQ_SMOOTH);
            let b = (k + FREQ_SMOOTH).min(bins - 1);
            let mut s = 0.0;
            let mut w = 0.0;
            for (j, r) in self.raw.iter().enumerate().take(b + 1).skip(a) {
                let wt = (FREQ_SMOOTH + 1 - j.abs_diff(k)) as f32;
                s += r * wt;
                w += wt;
            }
            let g = s / w;
            self.held[k] = g.max(self.held[k] * self.release);
            self.gain[k] = self.floor + (1.0 - self.floor) * self.held[k];
        }
        // Apply, resynthesise, overlap-add. Hann² at 75 % overlap sums to 1.5.
        let scale = 1.0 / (n as f32 * 1.5);
        for c in 0..self.ch {
            let (re, im) = (&mut self.re[c], &mut self.im[c]);
            for k in 0..bins {
                let g = self.gain[k];
                re[k] *= g;
                im[k] *= g;
                if k > 0 && k < n / 2 {
                    re[n - k] *= g;
                    im[n - k] *= g;
                }
            }
            self.fft.inverse(re, im);
            let ola = &mut self.ola[c];
            for i in 0..n {
                ola[i] += re[i] * scale * self.window[i];
            }
        }
        // The first hop is complete: emit it (after the start-up latency).
        let mut from = 0;
        if self.skip > 0 {
            from = self.skip.min(self.hop);
            self.skip -= from;
        }
        let left = self.total_in.saturating_sub(self.emitted) as usize;
        let take = (self.hop - from).min(left);
        for c in 0..self.ch {
            out[c].extend_from_slice(&self.ola[c][from..from + take]);
            self.ola[c].copy_within(self.hop.., 0);
            let len = self.ola[c].len();
            self.ola[c][len - self.hop..]
                .iter_mut()
                .for_each(|v| *v = 0.0);
            self.inp[c].drain(..self.hop);
        }
        self.emitted += take as u64;
    }

    /// Processes a chunk of the signal; output is appended to `out` (one
    /// `Vec` per channel), behind the input by up to a frame.
    pub fn push(&mut self, chunk: &[&[f32]], out: &mut [Vec<f32>]) {
        self.freeze();
        for (b, c) in self.inp.iter_mut().zip(chunk) {
            b.extend_from_slice(c);
        }
        self.total_in += chunk.first().map_or(0, |c| c.len()) as u64;
        while self.inp[0].len() >= self.n {
            self.frame_out(out);
        }
    }

    /// Ends the stream: everything still held comes out.
    pub fn finish(&mut self, out: &mut [Vec<f32>]) {
        self.freeze();
        while self.emitted < self.total_in {
            for b in &mut self.inp {
                if b.len() < self.n {
                    b.resize(self.n, 0.0);
                }
            }
            self.frame_out(out);
        }
    }
}

/// Denoises whole channels with a profile from `noise` (the same channel
/// count).
pub fn denoise(
    channels: &[&[f32]],
    noise: &[&[f32]],
    rate: f64,
    reduction_db: f64,
    sensitivity: f64,
) -> Vec<Vec<f32>> {
    let mut d = Denoiser::new(channels.len(), rate, reduction_db, sensitivity);
    d.profile(noise);
    let mut out = vec![Vec::new(); channels.len()];
    d.push(channels, &mut out);
    d.finish(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u32, amp: f32) -> Vec<f32> {
        let mut s = seed.wrapping_mul(2654435761).wrapping_add(1);
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * amp
            })
            .collect()
    }

    #[test]
    fn frame_lengths() {
        assert_eq!(frame_len(44100.0), 2048);
        assert_eq!(frame_len(48000.0), 2048);
        assert_eq!(frame_len(96000.0), 4096);
        assert_eq!(frame_len(8000.0), 512);
    }

    #[test]
    fn no_reduction_is_transparent() {
        let rate = 44100.0;
        let x: Vec<f32> = (0..30000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let nz = noise(10000, 3, 0.1);
        let y = denoise(&[&x], &[&nz], rate, 0.0, 1.5);
        assert_eq!(y[0].len(), x.len());
        let err = x
            .iter()
            .zip(&y[0])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(err < 1e-4, "max error {err}");
    }

    #[test]
    fn exact_length_in_chunks() {
        let rate = 48000.0;
        let x = noise(12345, 9, 0.2);
        let mut d = Denoiser::new(1, rate, 20.0, 1.5);
        d.profile(&[&x[..3000]]);
        let mut out = vec![Vec::new()];
        for part in x.chunks(777) {
            d.push(&[part], &mut out);
        }
        d.finish(&mut out);
        assert_eq!(out[0].len(), x.len());
    }

    #[test]
    fn gates_noise_keeps_tone() {
        let rate = 44100.0;
        let n = 88200;
        let nz = noise(n, 7, 0.1);
        let tone: Vec<f32> = (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate as f32).sin() * 0.3)
            .collect();
        let mix: Vec<f32> = tone.iter().zip(&nz).map(|(a, b)| a + b).collect();
        let profile = noise(22050, 11, 0.1);
        let y = denoise(&[&mix], &[&profile], rate, 30.0, 1.5);
        let snr = |s: &[f32]| {
            let (mut p, mut e) = (0.0f64, 0.0f64);
            for i in 4096..n - 4096 {
                p += (tone[i] as f64).powi(2);
                e += ((s[i] - tone[i]) as f64).powi(2);
            }
            10.0 * (p / e).log10()
        };
        let before = snr(&mix);
        let after = snr(&y[0]);
        assert!(after > before + 10.0, "SNR {before:.1} dB -> {after:.1} dB");
    }
}
