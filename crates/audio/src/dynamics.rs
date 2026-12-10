//! Gain, fades, and a look-ahead true-peak limiter.

use crate::loudness::Oversampler;
use std::collections::VecDeque;

/// dB to a linear factor.
pub fn db_to_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Multiplies every sample by `gain` (linear).
pub fn apply_gain(channels: &mut [&mut [f32]], gain: f32) {
    for c in channels.iter_mut() {
        for v in c.iter_mut() {
            *v *= gain;
        }
    }
}

/// Fade curve shapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FadeShape {
    /// Gain rises in a straight line.
    Linear,
    /// sin(πx/2): constant power through a crossfade with its mirror.
    EqualPower,
    /// Half a cosine: gentle at both ends.
    SCurve,
    /// Straight in dB, over 60 dB: slow start, fast finish (fade-in).
    Exponential,
    /// The mirror of exponential: fast start, slow finish.
    Logarithmic,
}

impl FadeShape {
    pub fn from_index(i: u32) -> Option<FadeShape> {
        Some(match i {
            0 => FadeShape::Linear,
            1 => FadeShape::EqualPower,
            2 => FadeShape::SCurve,
            3 => FadeShape::Exponential,
            4 => FadeShape::Logarithmic,
            _ => return None,
        })
    }

    /// The fade-in gain at progress `x` in [0, 1] (0 → 0, 1 → 1).
    pub fn gain(self, x: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        let exp = |x: f64| {
            let floor = 1e-3;
            ((10f64.powf(3.0 * (x - 1.0))) - floor) / (1.0 - floor)
        };
        match self {
            FadeShape::Linear => x,
            FadeShape::EqualPower => (std::f64::consts::FRAC_PI_2 * x).sin(),
            FadeShape::SCurve => 0.5 - 0.5 * (std::f64::consts::PI * x).cos(),
            FadeShape::Exponential => exp(x).max(0.0),
            FadeShape::Logarithmic => (1.0 - exp(1.0 - x)).min(1.0),
        }
    }
}

/// Applies a fade-in over the first `fade_in` samples and a fade-out over
/// the last `fade_out` samples of a signal `total` samples long, to a chunk
/// of it that starts at sample `start` (so a stream can be faded chunk by
/// chunk).
pub fn apply_fades(
    channels: &mut [&mut [f32]],
    start: u64,
    total: u64,
    fade_in: u64,
    fade_out: u64,
    shape: FadeShape,
) {
    let n = channels.first().map_or(0, |c| c.len());
    let out_from = total.saturating_sub(fade_out);
    for i in 0..n {
        let t = start + i as u64;
        let mut g = 1.0;
        if t < fade_in {
            g *= shape.gain((t as f64 + 0.5) / fade_in as f64);
        }
        if t >= out_from && fade_out > 0 {
            g *= shape.gain((total - t) as f64 / fade_out as f64 - 0.5 / fade_out as f64);
        }
        if g != 1.0 {
            let g = g as f32;
            for c in channels.iter_mut() {
                c[i] *= g;
            }
        }
    }
}

/// A look-ahead limiter that keeps the true peak (4× oversampled, linked
/// across channels) under a ceiling, after an optional gain.
///
/// For each sample it needs gain r = min(1, ceiling / true peak around it).
/// The gain applied is that need's minimum over the next `lookahead`
/// samples, released upward exponentially, then averaged over `lookahead`
/// samples: the average of values that are each at most r at the peak is
/// itself at most r there, so peaks are caught exactly, and the gain
/// moves smoothly (a straight ramp down over the look-ahead, no clicks).
/// The output is aligned with the input (the look-ahead delay is taken out)
/// and as long as it.
///
/// Studied: the sliding-minimum + moving-average construction described by
/// Geraint Luff (Signalsmith Audio), FFmpeg's alimiter, and BS.1770's
/// true-peak definition.
pub struct Limiter {
    ch: usize,
    gain: f32,
    ceiling: f32,
    look: usize,
    release: f32,
    os: Oversampler,
    /// Gained input at absolute indices (starting at -reach).
    inp: Vec<crate::wsola::Fifo>,
    total_in: u64,
    /// Next sample whose need is to be computed.
    r_next: u64,
    minq: VecDeque<(u64, f32)>,
    /// Next look-ahead minimum index to emit (m[j]).
    m_next: i64,
    held: f32,
    boxq: VecDeque<f32>,
    box_sum: f64,
    box_count: u32,
    emitted: u64,
    need: Vec<f32>,
    seg: Vec<f32>,
    /// The smallest gain applied, for reporting.
    pub min_gain: f32,
}

impl Limiter {
    /// `gain_db` is applied before limiting; `ceiling_db` is in dBTP.
    pub fn new(
        channels: usize,
        rate: f64,
        gain_db: f64,
        ceiling_db: f64,
        release_ms: f64,
        lookahead_ms: f64,
    ) -> Limiter {
        let os = Oversampler::for_rate(rate);
        let reach = os.reach() as i64 + 1;
        let look = ((lookahead_ms * rate / 1000.0).round() as usize).max(1);
        let release = 1.0 - (-1.0 / (release_ms.max(1.0) * rate / 1000.0)).exp();
        let mut inp: Vec<crate::wsola::Fifo> = (0..channels)
            .map(|_| crate::wsola::Fifo::new(-reach))
            .collect();
        for f in &mut inp {
            f.data.resize(reach as usize, 0.0);
        }
        Limiter {
            ch: channels,
            gain: db_to_gain(gain_db) as f32,
            // A hair under the ceiling for what interpolation misses.
            ceiling: db_to_gain(ceiling_db - 0.02) as f32,
            look,
            release: release as f32,
            os,
            inp,
            total_in: 0,
            r_next: 0,
            minq: VecDeque::new(),
            m_next: -(look as i64) + 1,
            held: 1.0,
            boxq: VecDeque::new(),
            box_sum: 0.0,
            box_count: 0,
            emitted: 0,
            need: Vec::new(),
            seg: Vec::new(),
            min_gain: 1.0,
        }
    }

    /// Samples of delay inside (the output still lines up with the input).
    pub fn latency(&self) -> usize {
        self.look + self.os.reach() + 1
    }

    pub fn push(&mut self, input: &[&[f32]], out: &mut [Vec<f32>]) {
        let n = input.first().map_or(0, |c| c.len());
        for (f, x) in self.inp.iter_mut().zip(input) {
            f.data.extend(x[..n].iter().map(|v| v * self.gain));
        }
        self.total_in += n as u64;
        self.run(false, out);
    }

    pub fn finish(&mut self, out: &mut [Vec<f32>]) {
        let pad = self.look + self.os.reach() + 4;
        for f in &mut self.inp {
            f.data.extend(std::iter::repeat_n(0.0, pad));
        }
        self.run(true, out);
    }

    /// The gain each sample of [start, end) needs: 1, or the ceiling over
    /// the largest oversampled value of all channels in the intervals on
    /// either side of it. Blocks whose samples (with the interpolator's
    /// reach) cannot reach the ceiling are skipped whole.
    fn needs(&mut self, start: u64, end: u64) {
        let reach = self.os.reach() as i64 + 1;
        self.need.clear();
        self.need.resize((end - start) as usize, 1.0);
        let real_end = end.min(self.total_in);
        if start >= real_end {
            return;
        }
        let mut m = 0.0f32;
        for f in &self.inp {
            let lo = (start as i64 - reach - f.off) as usize;
            let hi = (real_end as i64 + reach - f.off) as usize;
            for v in &f.data[lo..hi.min(f.data.len())] {
                m = m.max(v.abs());
            }
        }
        if self.os.bound(m) <= self.ceiling {
            return;
        }
        // seg[i] = peak over [start - 1 + i, start + i]
        let count = (real_end - start) as usize;
        self.seg.clear();
        self.seg.resize(count + 1, 0.0);
        for f in &self.inp {
            let base = (start as i64 - 1 - f.off) as usize;
            for (i, s) in self.seg.iter_mut().enumerate() {
                *s = s.max(self.os.peak_after(&f.data, base + i));
            }
        }
        for i in 0..count {
            let peak = self.seg[i].max(self.seg[i + 1]);
            if peak > self.ceiling {
                self.need[i] = self.ceiling / peak;
            }
        }
    }

    fn run(&mut self, last: bool, out: &mut [Vec<f32>]) {
        let reach = self.os.reach() as u64 + 2;
        let avail = (self.inp[0].end()).max(0) as u64;
        let look = self.look as u64;
        while self.r_next + reach < avail {
            let start = self.r_next;
            let end = (start + 256).min(avail - reach);
            self.needs(start, end);
            for k in start..end {
                let r = self.need[(k - start) as usize];
                while self.minq.back().is_some_and(|&(_, v)| v >= r) {
                    self.minq.pop_back();
                }
                self.minq.push_back((k, r));
                // m[j] = min r[j ..= j + look - 1] is known once r[j+look-1]
                // is. Before the start (j < 0) it is the minimum of what
                // there is: the first gains ramp down too, from 1.
                let j = k as i64 + 1 - look as i64;
                while self.minq.front().is_some_and(|&(i, _)| (i as i64) < j) {
                    self.minq.pop_front();
                }
                let m = self.minq.front().map_or(1.0, |&(_, v)| v);
                self.emit(j, m, out);
            }
            self.r_next = end;
        }
        if last {
            while self.emitted < self.total_in {
                let j = self.m_next;
                while self.minq.front().is_some_and(|&(i, _)| (i as i64) < j) {
                    self.minq.pop_front();
                }
                let m = self.minq.front().map_or(1.0, |&(_, v)| v);
                self.emit(j, m, out);
            }
        }
        let keep = self.emitted as i64 - 8 - self.os.reach() as i64;
        for f in &mut self.inp {
            f.drop_before(keep);
        }
    }

    fn emit(&mut self, j: i64, m: f32, out: &mut [Vec<f32>]) {
        self.m_next = j + 1;
        // Release: falls at once, rises exponentially.
        self.held = if m < self.held {
            m
        } else {
            self.held + (m - self.held) * self.release
        };
        // Box average over the last `look` held values.
        if self.box_count == 0 {
            for _ in 0..self.look {
                self.boxq.push_back(1.0);
            }
            self.box_sum = self.look as f64;
            self.box_count = 1;
        }
        let old = self.boxq.pop_front().unwrap_or(1.0);
        self.boxq.push_back(self.held);
        self.box_sum += self.held as f64 - old as f64;
        let g = (self.box_sum / self.look as f64).min(1.0) as f32;
        self.min_gain = self.min_gain.min(g);
        if j >= 0 && (j as u64) < self.total_in && self.emitted == j as u64 {
            for (o, f) in out.iter_mut().zip(&self.inp) {
                o.push(f.data[(j - f.off) as usize] * g);
            }
            self.emitted += 1;
        }
    }

    pub fn channels(&self) -> usize {
        self.ch
    }
}
