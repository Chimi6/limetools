//! Loudness and peak measurement after ITU-R BS.1770-4 and EBU R128
//! (Tech 3341 for momentary, short-term and integrated loudness, Tech 3342
//! for loudness range), with a true-peak meter.
//!
//! - **K-weighting**: the two biquads BS.1770-4 gives for 48 kHz (a high
//!   shelf and a high pass), carried to any other rate by mapping them back
//!   to their analog prototypes (inverse bilinear transform at 48 kHz) and
//!   forward again at the target rate, so 48 kHz gets the standard's own
//!   coefficients bit for bit. Filtered in f64.
//! - **Blocks**: the weighted mean square is kept per 10 ms sub-block
//!   (boundaries at round(k · rate / 100)), so momentary (400 ms) and
//!   short-term (3 s) loudness are known every 10 ms, finer than the 10 Hz
//!   Tech 3341 asks for; the maxima are taken on that grid. Gating blocks
//!   for the integrated loudness are the 400 ms windows every 100 ms
//!   (75 % overlap), with the absolute gate at -70 LUFS and the relative
//!   gate 10 LU below the abs-gated mean. Loudness range takes the 3 s
//!   windows every 100 ms, gates them at -70 LUFS and 20 LU below their
//!   mean, and is the spread from the 10th to the 95th percentile.
//! - **Channel weights**: 1.0 for front channels, 1.41 for surrounds, 0 for
//!   LFE, in Web Audio's channel order (L R C LFE SL SR for 5.1).
//! - **True peak**: 4× oversampling below 96 kHz (2× below 192 kHz, none
//!   above), through a 48-tap-per-phase Kaiser-windowed sinc interpolator
//!   that is flat to 85 % of Nyquist (BS.1770-4's example filter has 12
//!   taps per phase), refined around each new maximum by a parabola
//!   through the oversampled points. Blocks that cannot beat the running
//!   maximum (bounded by the filter's absolute sum) are skipped, so loud
//!   masters cost little more than quiet ones.
//!
//! Studied: BS.1770-4 itself, EBU Tech 3341/3342 and their test signals,
//! libebur128 (Jan Kokemüller) and FFmpeg's ebur128 and loudnorm filters.

use crate::window::{bessel_i0, kaiser, kaiser_beta, sinc};

/// Loudness of digital silence and of anything below the gates.
pub const SILENCE: f64 = f64::NEG_INFINITY;

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    /// The 48 kHz design carried to `rate` through its analog prototype:
    /// an inverse bilinear transform at 48 kHz and a forward one at `rate`,
    /// both prewarped at `f0` (the section's corner), so the response at
    /// `f0` is kept exactly and 48 kHz gets the original coefficients.
    fn from_48k(b: [f64; 3], a: [f64; 2], f0: f64, rate: f64) -> Biquad {
        let w0 = 2.0 * std::f64::consts::PI * f0;
        let c0 = w0 / (std::f64::consts::PI * f0 / 48000.0).tan();
        // Inverse bilinear: N(s) = s² (b0 - b1 + b2) + s 2c (b0 - b2) + c² (b0 + b1 + b2),
        // written with s/c so the coefficients stay well scaled.
        let analog = |b0: f64, b1: f64, b2: f64| {
            [
                b0 + b1 + b2,
                2.0 * (b0 - b2) / c0,
                (b0 - b1 + b2) / (c0 * c0),
            ]
        };
        let n = analog(b[0], b[1], b[2]);
        let d = analog(1.0, a[0], a[1]);
        let c1 = w0 / (std::f64::consts::PI * f0 / rate).tan();
        let digital = |p: [f64; 3]| {
            [
                p[2] * c1 * c1 + p[1] * c1 + p[0],
                2.0 * p[0] - 2.0 * p[2] * c1 * c1,
                p[2] * c1 * c1 - p[1] * c1 + p[0],
            ]
        };
        let nb = digital(n);
        let da = digital(d);
        Biquad {
            b0: nb[0] / da[0],
            b1: nb[1] / da[0],
            b2: nb[2] / da[0],
            a1: da[1] / da[0],
            a2: da[2] / da[0],
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline(always)]
    fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// The K-weighting filter pair for one channel at `rate`.
fn k_weighting(rate: f64) -> [Biquad; 2] {
    [
        Biquad::from_48k(
            [1.53512485958697, -2.69169618940638, 1.19839281085285],
            [-1.69065929318241, 0.73248077421585],
            1681.974450955533,
            rate,
        ),
        Biquad::from_48k(
            [1.0, -2.0, 1.0],
            [-1.99004745483398, 0.99007225036621],
            38.13547087602444,
            rate,
        ),
    ]
}

/// BS.1770 channel weights for a channel count, in Web Audio order.
pub fn default_weights(channels: usize) -> Vec<f64> {
    match channels {
        5 => vec![1.0, 1.0, 1.0, 1.41, 1.41],
        6 => vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41],
        n => vec![1.0; n],
    }
}

fn to_lufs(power: f64) -> f64 {
    if power > 0.0 {
        -0.691 + 10.0 * power.log10()
    } else {
        SILENCE
    }
}

fn to_db(amplitude: f64) -> f64 {
    if amplitude > 0.0 {
        20.0 * amplitude.log10()
    } else {
        SILENCE
    }
}

/// A polyphase interpolator for true-peak detection.
pub struct Oversampler {
    factor: usize,
    taps: usize,
    /// (factor - 1) phases × taps, phase p at offset p / factor.
    table: Vec<f32>,
    /// max over phases of the sum of |h|: |interpolated| <= bound · max |x|.
    bound: f32,
}

impl Oversampler {
    pub fn for_rate(rate: f64) -> Oversampler {
        let factor = if rate < 96000.0 {
            4
        } else if rate < 192000.0 {
            2
        } else {
            1
        };
        let half = 24usize;
        let taps = 2 * half;
        let (atten, pass) = (60.0, 0.85);
        let beta = kaiser_beta(atten);
        let i0b = bessel_i0(beta);
        let fc = (1.0 + pass) / 2.0;
        let t = half as f64;
        let mut table = Vec::with_capacity((factor - 1) * taps);
        let mut bound = 1.0f32;
        for p in 1..factor {
            let frac = p as f64 / factor as f64;
            let vals: Vec<f64> = (0..taps)
                .map(|k| {
                    let x = frac + half as f64 - 1.0 - k as f64;
                    fc * sinc(fc * x) * kaiser(x / t, beta, i0b)
                })
                .collect();
            let sum: f64 = vals.iter().sum();
            let mut abs = 0.0;
            for v in &vals {
                table.push((v / sum) as f32);
                abs += (v / sum).abs();
            }
            bound = bound.max(abs as f32);
        }
        Oversampler {
            factor,
            taps,
            table,
            bound,
        }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Samples of history needed before and after a sample.
    pub fn reach(&self) -> usize {
        self.taps / 2
    }

    /// The largest absolute value of the oversampled signal between sample
    /// `i` and `i + 1` (both included), `x` holding at least
    /// `reach()` samples on each side.
    #[inline]
    pub fn peak_after(&self, x: &[f32], i: usize) -> f32 {
        let taps = self.taps;
        let half = taps / 2;
        let mut vals = [0.0f32; 5];
        vals[0] = x[i];
        let win = &x[i + 1 - half..i + 1 + half];
        for p in 1..self.factor {
            vals[p] = crate::window::dot(win, &self.table[(p - 1) * taps..p * taps]);
        }
        vals[self.factor] = x[i + 1];
        let mut best = 0.0f32;
        let mut at = 0;
        for (k, v) in vals[..=self.factor].iter().enumerate() {
            if v.abs() > best {
                best = v.abs();
                at = k;
            }
        }
        // A parabola through the largest oversampled point and its
        // neighbours (inside this interval) catches most of what lies
        // between oversampled points.
        if at > 0 && at < self.factor {
            let (a, b, c) = (vals[at - 1].abs(), vals[at].abs(), vals[at + 1].abs());
            let den = a - 2.0 * b + c;
            if den < 0.0 {
                let d = 0.5 * (a - c) / den;
                let peak = b - 0.25 * (a - c) * d;
                if peak > best && d.abs() <= 0.5 {
                    best = peak;
                }
            }
        }
        best
    }

    /// The upper bound of `peak_after` over a stretch whose samples (with
    /// `reach()` on both sides) are at most `max_abs` in magnitude.
    pub fn bound(&self, max_abs: f32) -> f32 {
        max_abs * self.bound
    }
}

/// A streaming loudness and peak meter.
pub struct Meter {
    ch: usize,
    rate: f64,
    weights: Vec<f64>,
    filters: Vec<[Biquad; 2]>,
    // 10 ms sub-blocks
    sub_index: u64,
    sub_end: u64,
    samples: u64,
    acc: f64,
    acc_n: u64,
    /// Ring of the last 300 sub-blocks: (energy, samples).
    ring: Vec<(f64, u64)>,
    subs_done: u64,
    /// Mean powers of the 400 ms gating blocks (every 100 ms).
    blocks: Vec<f64>,
    /// Mean powers of the 3 s windows (every 100 ms), for loudness range.
    short_blocks: Vec<f64>,
    momentary_max: f64,
    short_max: f64,
    /// Momentary and short-term loudness every 100 ms (LUFS, f32).
    momentary_series: Vec<f32>,
    short_series: Vec<f32>,
    // peaks
    os: Oversampler,
    hist: Vec<Vec<f32>>,
    /// Absolute sample index of hist[_][0] (starts at -reach: silence
    /// before the first sample).
    hist_off: i64,
    /// Next sample whose following interval is still to be scanned.
    tp_next: u64,
    true_peak: Vec<f32>,
    sample_peak: Vec<f32>,
}

/// What a meter measured.
#[derive(Clone, Debug, PartialEq)]
pub struct Loudness {
    /// Integrated loudness, LUFS (-inf when everything is gated out).
    pub integrated: f64,
    /// Loudness range, LU.
    pub range: f64,
    /// Largest momentary (400 ms) loudness, LUFS.
    pub momentary_max: f64,
    /// Largest short-term (3 s) loudness, LUFS.
    pub short_term_max: f64,
    /// True peak over all channels, dBTP.
    pub true_peak: f64,
    /// Sample peak over all channels, dBFS.
    pub sample_peak: f64,
    /// True peak of each channel, dBTP.
    pub channel_true_peaks: Vec<f64>,
    /// Seconds measured.
    pub duration: f64,
}

impl Meter {
    pub fn new(channels: usize, rate: f64) -> Meter {
        let os = Oversampler::for_rate(rate);
        let reach = os.reach();
        Meter {
            ch: channels,
            rate,
            weights: default_weights(channels),
            filters: (0..channels).map(|_| k_weighting(rate)).collect(),
            sub_index: 0,
            sub_end: (rate / 100.0).round().max(1.0) as u64,
            samples: 0,
            acc: 0.0,
            acc_n: 0,
            ring: vec![(0.0, 0); 300],
            subs_done: 0,
            blocks: Vec::new(),
            short_blocks: Vec::new(),
            momentary_max: 0.0,
            short_max: 0.0,
            momentary_series: Vec::new(),
            short_series: Vec::new(),
            hist: (0..channels).map(|_| vec![0.0; reach]).collect(),
            hist_off: -(reach as i64),
            // Like the end (see `finish`), the start: no interval whose
            // interpolation would reach before the first sample.
            tp_next: reach as u64 - 1,
            os,
            true_peak: vec![0.0; channels],
            sample_peak: vec![0.0; channels],
        }
    }

    /// Replaces the BS.1770 channel weights (one per channel).
    pub fn set_weights(&mut self, weights: &[f64]) {
        for (w, v) in self.weights.iter_mut().zip(weights) {
            *w = *v;
        }
    }

    pub fn channels(&self) -> usize {
        self.ch
    }

    /// Measures the next samples (one slice per channel, equal lengths).
    pub fn push(&mut self, input: &[&[f32]]) {
        let n = input.first().map_or(0, |c| c.len());
        let mut done = 0;
        while done < n {
            let take = ((self.sub_end - self.samples) as usize).min(n - done);
            // Two channels per loop: the filters are recursive, so a lone
            // channel waits on each sample's result; two interleave.
            let mut c = 0;
            while c < input.len() {
                let (lo, hi) = self.filters.split_at_mut(c + 1);
                let fa = &mut lo[c];
                let xa = &input[c][done..done + take];
                if c + 1 < input.len() {
                    let fb = &mut hi[0];
                    let xb = &input[c + 1][done..done + take];
                    let (mut ea, mut eb) = (0.0, 0.0);
                    for (&va, &vb) in xa.iter().zip(xb) {
                        let ya = fa[0].tick(va as f64);
                        let yb = fb[0].tick(vb as f64);
                        let ya = fa[1].tick(ya);
                        let yb = fb[1].tick(yb);
                        ea += ya * ya;
                        eb += yb * yb;
                    }
                    self.acc += self.weights[c] * ea + self.weights[c + 1] * eb;
                    c += 2;
                } else {
                    let mut e = 0.0;
                    for &v in xa {
                        let y = fa[0].tick(v as f64);
                        let y = fa[1].tick(y);
                        e += y * y;
                    }
                    self.acc += self.weights[c] * e;
                    c += 1;
                }
            }
            self.acc_n += take as u64;
            self.samples += take as u64;
            done += take;
            if self.samples == self.sub_end {
                self.close_sub();
            }
        }
        self.peaks(input, n);
    }

    fn close_sub(&mut self) {
        let slot = (self.subs_done % 300) as usize;
        self.ring[slot] = (self.acc, self.acc_n);
        self.subs_done += 1;
        self.acc = 0.0;
        self.acc_n = 0;
        self.sub_index += 1;
        self.sub_end = ((self.sub_index + 1) as f64 * self.rate / 100.0).round() as u64;
        let window = |ring: &[(f64, u64)], last: u64, len: u64| {
            let (mut e, mut n) = (0.0, 0u64);
            for k in 0..len {
                let (ee, nn) = ring[((last - k) % 300) as usize];
                e += ee;
                n += nn;
            }
            if n > 0 { e / n as f64 } else { 0.0 }
        };
        let last = self.subs_done - 1;
        if self.subs_done >= 40 {
            let m = window(&self.ring, last, 40);
            self.momentary_max = self.momentary_max.max(m);
            if self.subs_done % 10 == 0 {
                self.blocks.push(m);
                self.momentary_series.push(to_lufs(m) as f32);
                if self.subs_done >= 300 {
                    let s = window(&self.ring, last, 300);
                    self.short_blocks.push(s);
                    self.short_series.push(to_lufs(s) as f32);
                } else {
                    self.short_series.push(f32::NEG_INFINITY);
                }
            }
        } else if self.subs_done % 10 == 0 {
            self.momentary_series.push(f32::NEG_INFINITY);
            self.short_series.push(f32::NEG_INFINITY);
        }
        if self.subs_done >= 300 {
            let s = window(&self.ring, last, 300);
            self.short_max = self.short_max.max(s);
        }
    }

    fn peaks(&mut self, input: &[&[f32]], n: usize) {
        let reach = self.os.reach();
        for (c, x) in input.iter().enumerate() {
            let sp = &mut self.sample_peak[c];
            for &v in &x[..n] {
                *sp = sp.max(v.abs());
            }
            self.hist[c].extend_from_slice(&x[..n]);
        }
        // Scan every interval [i, i+1] whose right reach is now present.
        let end = (self.hist_off + self.hist[0].len() as i64 - reach as i64).max(0) as u64;
        self.scan_true_peak(end);
    }

    fn scan_true_peak(&mut self, end: u64) {
        let reach = self.os.reach();
        if self.os.factor() == 1 {
            for c in 0..self.ch {
                self.true_peak[c] = self.true_peak[c].max(self.sample_peak[c]);
            }
            self.tp_next = self.tp_next.max(end);
        }
        if end > self.tp_next && self.os.factor() > 1 {
            const BLOCK: usize = 64;
            for c in 0..self.ch {
                let h = &self.hist[c];
                let mut tp = self.true_peak[c];
                let mut i = self.tp_next;
                while i < end {
                    let blk_end = (i + BLOCK as u64).min(end);
                    // Sample k is at h[k - hist_off]; the intervals of
                    // this block read `reach` samples beyond each end.
                    let lo = (i as i64 - self.hist_off) as usize - reach;
                    let hi = ((blk_end as i64 - self.hist_off) as usize + reach + 1).min(h.len());
                    let m = h[lo..hi].iter().fold(0.0f32, |a, v| a.max(v.abs()));
                    if self.os.bound(m) > tp {
                        for k in i..blk_end {
                            let at = (k as i64 - self.hist_off) as usize;
                            tp = tp.max(self.os.peak_after(h, at));
                        }
                    }
                    i = blk_end;
                }
                self.true_peak[c] = tp;
            }
            self.tp_next = end;
        }
        // Drop history no later interval needs.
        let drop = (self.tp_next as i64 - self.hist_off) as usize - reach;
        if drop > 1 << 16 && drop >= self.hist[0].len() / 2 {
            for h in &mut self.hist {
                h.drain(..drop);
            }
            self.hist_off += drop as i64;
        }
    }

    /// The measurement of everything pushed. The intervals within the
    /// interpolator's reach of the end are not interpolated: past the last
    /// sample there is nothing to reconstruct from, and padding with
    /// silence would read the cut as a step (and its ringing as a peak).
    /// Their samples still count through the sample peak.
    pub fn finish(&mut self) -> Loudness {
        self.result()
    }

    /// The measurement of what has been pushed (the true peak covers every
    /// interval but the last `reach()` ones).
    pub fn result(&self) -> Loudness {
        let integrated = gated_mean(&self.blocks, -10.0);
        let range = loudness_range(&self.short_blocks);
        let tp: Vec<f64> = self
            .true_peak
            .iter()
            .zip(&self.sample_peak)
            .map(|(&t, &s)| to_db(t.max(s) as f64))
            .collect();
        let sp = self.sample_peak.iter().fold(0.0f32, |a, &b| a.max(b));
        Loudness {
            integrated,
            range,
            momentary_max: to_lufs(self.momentary_max),
            short_term_max: to_lufs(self.short_max),
            true_peak: tp.iter().cloned().fold(SILENCE, f64::max),
            sample_peak: to_db(sp as f64),
            channel_true_peaks: tp,
            duration: self.samples as f64 / self.rate,
        }
    }

    /// Momentary loudness every 100 ms (LUFS; -inf before 400 ms).
    pub fn momentary_series(&self) -> &[f32] {
        &self.momentary_series
    }

    /// Short-term loudness every 100 ms (LUFS; -inf before 3 s).
    pub fn short_term_series(&self) -> &[f32] {
        &self.short_series
    }
}

/// BS.1770 two-stage gating: absolute at -70 LUFS, then `relative` LU below
/// the mean of what passed.
fn gated_mean(blocks: &[f64], relative: f64) -> f64 {
    let abs_gate = 10f64.powf((-70.0 + 0.691) / 10.0);
    let (mut sum, mut n) = (0.0, 0usize);
    for &b in blocks {
        if b > abs_gate {
            sum += b;
            n += 1;
        }
    }
    if n == 0 {
        return SILENCE;
    }
    let rel_gate = sum / n as f64 * 10f64.powf(relative / 10.0);
    let (mut sum2, mut n2) = (0.0, 0usize);
    for &b in blocks {
        if b > abs_gate && b > rel_gate {
            sum2 += b;
            n2 += 1;
        }
    }
    if n2 == 0 {
        SILENCE
    } else {
        to_lufs(sum2 / n2 as f64)
    }
}

/// EBU Tech 3342 loudness range from the short-term powers.
fn loudness_range(short: &[f64]) -> f64 {
    let abs_gate = 10f64.powf((-70.0 + 0.691) / 10.0);
    let passed: Vec<f64> = short.iter().cloned().filter(|&b| b > abs_gate).collect();
    if passed.is_empty() {
        return 0.0;
    }
    let mean = passed.iter().sum::<f64>() / passed.len() as f64;
    let rel_gate = mean * 10f64.powf(-20.0 / 10.0);
    let mut l: Vec<f64> = passed
        .iter()
        .filter(|&&b| b > rel_gate)
        .map(|&b| to_lufs(b))
        .collect();
    if l.len() < 2 {
        return 0.0;
    }
    l.sort_unstable_by(f64::total_cmp);
    let pct = |p: f64| {
        let pos = p * (l.len() - 1) as f64;
        let i = pos.floor() as usize;
        let f = pos - i as f64;
        if i + 1 < l.len() {
            l[i] + f * (l[i + 1] - l[i])
        } else {
            l[i]
        }
    };
    pct(0.95) - pct(0.10)
}

/// Measures whole channels at once.
pub fn measure(input: &[&[f32]], rate: f64) -> Loudness {
    let mut m = Meter::new(input.len(), rate);
    m.push(input);
    m.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k_weighting_at_48k_is_the_standards() {
        let [a, b] = k_weighting(48000.0);
        assert!((a.b0 - 1.53512485958697).abs() < 1e-12);
        assert!((a.a2 - 0.73248077421585).abs() < 1e-12);
        assert!((b.a1 + 1.99004745483398).abs() < 1e-12);
    }

    fn gain_at(rate: f64, f: f64) -> f64 {
        // |H(e^{jw})| of the cascade.
        let w = 2.0 * std::f64::consts::PI * f / rate;
        let mut g = 1.0;
        for q in k_weighting(rate) {
            let (c1, s1, c2, s2) = (w.cos(), -w.sin(), (2.0 * w).cos(), -(2.0 * w).sin());
            let nr = q.b0 + q.b1 * c1 + q.b2 * c2;
            let ni = q.b1 * s1 + q.b2 * s2;
            let dr = 1.0 + q.a1 * c1 + q.a2 * c2;
            let di = q.a1 * s1 + q.a2 * s2;
            g *= ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt();
        }
        20.0 * g.log10()
    }

    #[test]
    fn k_weighting_is_rate_independent_where_it_matters() {
        let g48 = gain_at(48000.0, 1000.0);
        assert!((g48 - 0.691).abs() < 0.01, "{g48}");
        for rate in [16000.0, 22050.0, 44100.0, 96000.0, 192000.0] {
            for f in [20.0, 100.0, 1000.0, 2000.0, 3000.0] {
                if f > rate / 4.0 {
                    continue;
                }
                let d = gain_at(rate, f) - gain_at(48000.0, f);
                let tol = if rate < 32000.0 { 0.1 } else { 0.01 };
                assert!(d.abs() < tol, "rate {rate} f {f}: {d}");
            }
        }
    }
}
