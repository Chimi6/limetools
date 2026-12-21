//! Spectral edits: boxes drawn on a spectrogram (a time span × a frequency
//! band) that remove, turn down or boost what is inside, applied as an STFT
//! mask.
//!
//! The analysis and synthesis window is a periodic Hann of `n` points
//! (about 40 ms; [`default_fft_size`]) at a quarter hop, where the squared
//! windows sum to exactly 3/2 at every sample, so a frame whose mask is 1
//! gives its input back. Each frame's mask is the product, over the boxes
//! that reach its centre, of `1 + (gain - 1) · wt · wf`, with `wt` and `wf`
//! the box's raised-cosine feather weights in time and in frequency
//! ([`feather_weight`]). Only frames whose centre lies inside a box are
//! transformed (with three frames either side so every written sample has
//! all four of its frames); runs of such frames under eight frames apart
//! are merged. Every sample outside those runs is copied bit for bit.
//!
//! This is the same maths as LimeKit's Audio Studio
//! (`studio/audio/spectral.ts`), which it replaces: same window, hop,
//! runs, feather and gains, with the transforms in `f32` (two channels per
//! complex FFT) and the overlap-add in `f64`. It matches it to about 1e-7
//! RMS.
//!
//! [`spectral_mask_range`] computes only a span of the output from only the
//! input around it, so an editor can patch the part of a long recording an
//! edit changed ([`spectral_span`] says which part that is).

use crate::fft::Fft;
use std::f64::consts::PI;

/// At or below this gain (dB) a box removes what it covers.
pub const REMOVE_DB: f64 = -120.0;

/// The sum of the squared periodic Hann window at a quarter hop.
const COLA: f64 = 1.5;

/// Runs of transformed frames closer than this many frames are merged.
const MERGE_GAP: i64 = 8;

/// One box, in frames (samples per channel) and Hz.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpectralEdit {
    pub from_frame: f64,
    pub to_frame: f64,
    pub lo_hz: f64,
    pub hi_hz: f64,
    /// dB: at or below [`REMOVE_DB`] removes.
    pub gain_db: f64,
    /// 0 to 1: the share of the box, from each edge in, over which the
    /// change fades in (0 a hard edge, 1 full strength only at the centre).
    pub feather: f64,
    pub on: bool,
}

/// The box's gain as a factor (0 for remove).
pub fn box_gain(gain_db: f64) -> f64 {
    if gain_db <= REMOVE_DB {
        0.0
    } else {
        10f64.powf(gain_db / 20.0)
    }
}

/// How much of a box's change applies at `x` in a box from `a` to `b`
/// with `feather`: 0 outside, rising along a raised cosine over
/// `feather · (b - a) / 2` from each edge, 1 in the middle.
pub fn feather_weight(x: f64, a: f64, b: f64, feather: f64) -> f64 {
    if !(x >= a && x <= b) {
        return 0.0;
    }
    let r = feather.clamp(0.0, 1.0) * (b - a) / 2.0;
    if r <= 0.0 {
        return 1.0;
    }
    let d = (x - a).min(b - x);
    if d >= r {
        1.0
    } else {
        0.5 - 0.5 * (PI * d / r).cos()
    }
}

/// The gain on a point with `weight` of a box: 1 at 0, `gain` at 1.
pub fn weighted_gain(gain: f64, weight: f64) -> f64 {
    1.0 + (gain - 1.0) * weight
}

/// The FFT size for a sample rate: the power of two at or above 40 ms
/// (2048 at 44.1 and 48 kHz), 256 to 16384.
pub fn default_fft_size(rate: f64) -> usize {
    let target = (rate * 0.04).round().max(0.0) as usize;
    target.max(2).next_power_of_two().clamp(256, 16384)
}

/// A box in the mask's terms, with its frequency weights.
struct BoxPlan {
    s0: f64,
    s1: f64,
    gain: f64,
    feather: f64,
    /// Bins `lo..=hi` and their weights `wf`.
    lo: usize,
    wf: Vec<f64>,
    any: bool,
}

/// The boxes that do something, the runs of frames they touch.
struct Plan {
    n: usize,
    hop: usize,
    boxes: Vec<BoxPlan>,
    /// Merged runs of frames [ka, kb].
    runs: Vec<(i64, i64)>,
}

fn div_floor(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

impl Plan {
    fn new(rate: f64, edits: &[SpectralEdit], fft_size: usize) -> Plan {
        let n = fft_size;
        let hop = n / 4;
        let nyq = rate / 2.0;
        let bins = n / 2 + 1;
        let hz = rate / n as f64;
        let boxes: Vec<BoxPlan> = edits
            .iter()
            .filter(|e| e.on && box_gain(e.gain_db) != 1.0 && e.hi_hz > e.lo_hz && e.lo_hz < nyq)
            .map(|e| {
                let hi_hz = e.hi_hz.min(nyq);
                let lo = ((e.lo_hz / hz).floor().max(0.0) as usize).min(bins - 1);
                let hi = ((hi_hz / hz).ceil().max(0.0) as usize).min(bins - 1);
                let wf: Vec<f64> = (lo..=hi)
                    .map(|i| feather_weight(i as f64 * hz, e.lo_hz, hi_hz, e.feather))
                    .collect();
                let any = wf.iter().any(|&w| w > 0.0);
                BoxPlan {
                    s0: e.from_frame,
                    s1: e.to_frame,
                    gain: box_gain(e.gain_db),
                    feather: e.feather,
                    lo,
                    wf,
                    any,
                }
            })
            .collect();
        let half = n as f64 / 2.0;
        let mut runs: Vec<(i64, i64)> = Vec::new();
        for b in &boxes {
            let ka = ((b.s0 - half) / hop as f64).ceil();
            let kb = ((b.s1 - half) / hop as f64).floor();
            if ka.is_finite() && kb.is_finite() && kb >= ka {
                runs.push((ka as i64, kb as i64));
            }
        }
        // By start: an insertion sort (a few boxes; the library sorts
        // would add 5 KB to the module).
        for i in 1..runs.len() {
            let mut j = i;
            while j > 0 && runs[j - 1].0 > runs[j].0 {
                runs.swap(j - 1, j);
                j -= 1;
            }
        }
        let mut merged: Vec<(i64, i64)> = Vec::new();
        for r in runs {
            match merged.last_mut() {
                Some(last) if r.0 <= last.1 + MERGE_GAP => last.1 = last.1.max(r.1),
                _ => merged.push(r),
            }
        }
        Plan {
            n,
            hop,
            boxes,
            runs: merged,
        }
    }

    /// The samples run `r` writes: [ka · hop, (kb + 4) · hop) within the signal.
    fn written(&self, r: (i64, i64), total: usize) -> (usize, usize) {
        let hop = self.hop as i64;
        let w0 = (r.0 * hop).max(0) as usize;
        let w1 = ((r.1 + 4) * hop).clamp(0, total as i64) as usize;
        (w0.min(total), w1)
    }

    /// The mask of the frame starting at sample `s`, into `mask` (bins),
    /// which is all 1 outside the bins returned: [lo, hi], or None when no
    /// box touches the frame (the mask is then all 1).
    fn mask(&self, s: i64, mask: &mut [f64]) -> Option<(usize, usize)> {
        let c = s as f64 + self.n as f64 / 2.0;
        let mut band: Option<(usize, usize)> = None;
        for b in &self.boxes {
            let wt = feather_weight(c, b.s0, b.s1, b.feather);
            if wt <= 0.0 || !b.any {
                continue;
            }
            let hi = b.lo + b.wf.len() - 1;
            band = Some(band.map_or((b.lo, hi), |(l, h)| (l.min(b.lo), h.max(hi))));
            for (m, &wf) in mask[b.lo..=hi].iter_mut().zip(&b.wf) {
                *m *= weighted_gain(b.gain, wt * wf);
            }
        }
        band
    }
}

/// The span [start, end) of a `total`-frame signal that `edits` can change
/// (None when they change nothing). Samples outside it come out of
/// [`spectral_mask`] bit for bit.
pub fn spectral_span(
    total: usize,
    rate: f64,
    edits: &[SpectralEdit],
    fft_size: Option<usize>,
) -> Option<(usize, usize)> {
    let plan = Plan::new(
        rate,
        edits,
        fft_size.unwrap_or_else(|| default_fft_size(rate)),
    );
    let mut span: Option<(usize, usize)> = None;
    for &r in &plan.runs {
        let (a, b) = plan.written(r, total);
        if b > a {
            span = Some(match span {
                Some((x, y)) => (x.min(a), y.max(b)),
                None => (a, b),
            });
        }
    }
    span
}

/// `input` (planar channels) with `edits` applied. `fft_size` is a power
/// of two, 64 to 32768 (default [`default_fft_size`]).
pub fn spectral_mask(
    input: &[&[f32]],
    rate: f64,
    edits: &[SpectralEdit],
    fft_size: Option<usize>,
) -> Vec<Vec<f32>> {
    let total = input.first().map_or(0, |c| c.len());
    spectral_mask_range(input, 0, total, rate, edits, fft_size, 0, total)
}

/// Samples [start, end) of what [`spectral_mask`] gives for a signal of
/// `total` frames, from `window`: channels holding samples [offset,
/// offset + len) of the input, which must cover [start - n, end + n)
/// within the signal (`n` the FFT size). Only the frames that write into
/// the span are transformed. The result is identical to that part of the
/// whole-signal output.
#[allow(clippy::too_many_arguments)]
pub fn spectral_mask_range(
    window: &[&[f32]],
    offset: usize,
    total: usize,
    rate: f64,
    edits: &[SpectralEdit],
    fft_size: Option<usize>,
    start: usize,
    end: usize,
) -> Vec<Vec<f32>> {
    let end = end.min(total);
    let start = start.min(end);
    let n = fft_size.unwrap_or_else(|| default_fft_size(rate));
    assert!(
        n.is_power_of_two() && n >= 64,
        "FFT size must be a power of two, at least 64"
    );
    let ch = window.len();
    let src = Source {
        window,
        offset,
        total,
    };
    let mut out: Vec<Vec<f32>> = (0..ch)
        .map(|c| {
            let mut v = vec![0.0; end - start];
            src.read(c, start as i64, &mut v);
            v
        })
        .collect();
    if ch == 0 || start == end {
        return out;
    }
    let plan = Plan::new(rate, edits, n);
    if plan.runs.is_empty() {
        return out;
    }
    let mut k = Kernel::new(n);
    for &r in &plan.runs {
        let (w0, w1) = plan.written(r, total);
        let (a, b) = (w0.max(start), w1.min(end));
        if a >= b {
            continue;
        }
        let hop = plan.hop as i64;
        let k_first = (div_floor(a as i64 - n as i64, hop) + 1).max(r.0 - 3);
        let k_last = div_floor(b as i64 - 1, hop).min(r.1 + 3);
        let mut c = 0;
        while c < ch {
            let pair = (c, if c + 1 < ch { Some(c + 1) } else { None });
            k.run(&plan, &src, pair, k_first, k_last, (a, b), start, &mut out);
            c += 2;
        }
    }
    out
}

/// The input: samples [offset, offset + len) of a `total`-frame signal.
pub(crate) struct Source<'a> {
    pub(crate) window: &'a [&'a [f32]],
    pub(crate) offset: usize,
    pub(crate) total: usize,
}

impl Source<'_> {
    /// Samples [s, s + dst.len()) of channel `c`, 0 outside the signal.
    pub(crate) fn read(&self, c: usize, s: i64, dst: &mut [f32]) {
        let w = self.window[c];
        let lo = (self.offset as i64).max(0);
        let hi = ((self.offset + w.len()).min(self.total)) as i64;
        let a = s.max(lo);
        let b = (s + dst.len() as i64).min(hi);
        if b <= a {
            dst.fill(0.0);
            return;
        }
        let (d0, d1) = ((a - s) as usize, (b - s) as usize);
        dst[..d0].fill(0.0);
        dst[d1..].fill(0.0);
        let w0 = (a - self.offset as i64) as usize;
        dst[d0..d1].copy_from_slice(&w[w0..w0 + (d1 - d0)]);
    }
}

/// The transforms and buffers of one FFT size.
struct Kernel {
    n: usize,
    fft: Fft,
    win: Vec<f32>,
    win64: Vec<f64>,
    /// The synthesis window with the inverse transform's 1/n.
    syn: Vec<f32>,
    zr: Vec<f32>,
    zi: Vec<f32>,
    /// The mask, all 1 between frames.
    mask: Vec<f64>,
    /// Overlap-add rings: sample s + i of the frame at s is at
    /// (ring + i) mod n.
    acc: [Vec<f64>; 2],
    ring: usize,
}

impl Kernel {
    fn new(n: usize) -> Kernel {
        let win: Vec<f32> = (0..n)
            .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()) as f32)
            .collect();
        let win64 = win.iter().map(|&w| w as f64).collect();
        let syn = win.iter().map(|&w| w / n as f32).collect();
        Kernel {
            n,
            fft: Fft::new(n),
            win,
            win64,
            syn,
            zr: vec![0.0; n],
            zi: vec![0.0; n],
            mask: vec![1.0; n / 2 + 1],
            acc: [vec![0.0; n], vec![0.0; n]],
            ring: 0,
        }
    }

    /// Adds `y · w` (f32 products) to the ring at the current frame.
    #[inline(always)]
    fn add_product(acc: &mut [f64], ring: usize, y: &[f32], w: &[f32]) {
        let n = acc.len();
        let (head, tail) = acc.split_at_mut(ring);
        let (y0, y1) = y.split_at(n - ring);
        let (w0, w1) = w.split_at(n - ring);
        for (part, y, w) in [(tail, y0, w0), (head, y1, w1)] {
            for ((a, &y), &w) in part.iter_mut().zip(y).zip(w) {
                *a += (y * w) as f64;
            }
        }
    }

    /// Adds `(x · w) · w` (in f64, the way the identity frames sum
    /// exactly) to the ring at the current frame.
    #[inline(always)]
    fn add_identity(acc: &mut [f64], ring: usize, x: &[f32], w: &[f64]) {
        let n = acc.len();
        let (head, tail) = acc.split_at_mut(ring);
        let (x0, x1) = x.split_at(n - ring);
        let (w0, w1) = w.split_at(n - ring);
        for (part, x, w) in [(tail, x0, w0), (head, x1, w1)] {
            for ((a, &x), &w) in part.iter_mut().zip(x).zip(w) {
                *a += (x as f64 * w) * w;
            }
        }
    }

    /// Frames `k_first..=k_last` of channels `pair` (the second may be
    /// absent), writing samples [a, b) of the output (indexed from `start`).
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        plan: &Plan,
        src: &Source,
        pair: (usize, Option<usize>),
        k_first: i64,
        k_last: i64,
        (a, b): (usize, usize),
        start: usize,
        out: &mut [Vec<f32>],
    ) {
        let n = self.n;
        let hop = plan.hop;
        let chans = [Some(pair.0), pair.1];
        for acc in &mut self.acc {
            acc.fill(0.0);
        }
        self.ring = 0;
        for k in k_first..=k_last {
            let s = k * hop as i64;
            if let Some((lo, hi)) = plan.mask(s, &mut self.mask) {
                src.read(pair.0, s, &mut self.zr);
                match pair.1 {
                    Some(cb) => src.read(cb, s, &mut self.zi),
                    None => self.zi.fill(0.0),
                }
                for ((r, i), &w) in self.zr.iter_mut().zip(self.zi.iter_mut()).zip(&self.win) {
                    *r *= w;
                    *i *= w;
                }
                self.fft.forward(&mut self.zr, &mut self.zi);
                // The mask is real and the same on both halves of the
                // spectrum, so it masks both channels at once; it is 1
                // outside [lo, hi].
                for j in lo..=hi {
                    let m = self.mask[j] as f32;
                    self.zr[j] *= m;
                    self.zi[j] *= m;
                    let jj = (n - j) & (n - 1);
                    if jj != j {
                        self.zr[jj] *= m;
                        self.zi[jj] *= m;
                    }
                    self.mask[j] = 1.0;
                }
                self.fft.inverse(&mut self.zr, &mut self.zi);
                Self::add_product(&mut self.acc[0], self.ring, &self.zr, &self.syn);
                if pair.1.is_some() {
                    Self::add_product(&mut self.acc[1], self.ring, &self.zi, &self.syn);
                }
            } else {
                // A mask of 1 gives the frame back: no transforms.
                for (slot, ch) in chans.iter().enumerate() {
                    let Some(c) = *ch else { continue };
                    src.read(c, s, &mut self.zr);
                    Self::add_identity(&mut self.acc[slot], self.ring, &self.zr, &self.win64);
                }
            }
            // Samples [s, s + hop) now have all four frames.
            let t0 = s.max(a as i64);
            let t1 = (s + hop as i64).min(b as i64);
            for (slot, ch) in chans.iter().enumerate() {
                let Some(c) = *ch else { continue };
                let ring = &mut self.acc[slot][self.ring..self.ring + hop];
                if t1 > t0 {
                    let j0 = (t0 - s) as usize;
                    let j1 = (t1 - s) as usize;
                    let dst = &mut out[c][t0 as usize - start..t1 as usize - start];
                    for (o, &v) in dst.iter_mut().zip(&ring[j0..j1]) {
                        *o = (v / COLA) as f32;
                    }
                }
                ring.fill(0.0);
            }
            self.ring = (self.ring + hop) % n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feather_shape() {
        assert_eq!(feather_weight(-1.0, 0.0, 10.0, 0.5), 0.0);
        assert_eq!(feather_weight(11.0, 0.0, 10.0, 0.5), 0.0);
        assert_eq!(feather_weight(5.0, 0.0, 10.0, 1.0), 1.0);
        assert_eq!(feather_weight(0.0, 0.0, 10.0, 0.0), 1.0);
        // Half way up the ramp (r = 2.5): a raised cosine reads 1/2.
        assert!((feather_weight(1.25, 0.0, 10.0, 0.5) - 0.5).abs() < 1e-12);
        assert!((feather_weight(8.75, 0.0, 10.0, 0.5) - 0.5).abs() < 1e-12);
        assert_eq!(feather_weight(0.0, 0.0, 10.0, 0.5), 0.0);
        assert_eq!(weighted_gain(0.0, 0.25), 0.75);
        assert_eq!(box_gain(-120.0), 0.0);
        assert!((box_gain(-6.0) - 0.501_187).abs() < 1e-6);
    }

    #[test]
    fn default_sizes() {
        assert_eq!(default_fft_size(44100.0), 2048);
        assert_eq!(default_fft_size(48000.0), 2048);
        assert_eq!(default_fft_size(8000.0), 512);
        assert_eq!(default_fft_size(1000.0), 256);
    }
}
