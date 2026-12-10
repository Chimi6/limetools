//! Time-stretch and pitch shift: the method choice, and pitch shift as a
//! stretch followed by a resample.

use crate::resample::{Quality, Resampler};
use crate::vocoder::Vocoder;
use crate::wsola::Wsola;

/// The time-stretch algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Phase vocoder (peak-locked phases, group-delay integration): best
    /// on sustained, tonal material (no stutter, no level flutter, less
    /// pre-echo when slowing down); softens attacks.
    Vocoder,
    /// Waveform-similarity overlap-add, the default: measured closest to
    /// the input on speech, drums and full mixes, and five to ten times
    /// faster than the vocoder.
    Wsola,
}

enum Core {
    V(Box<Vocoder>),
    W(Box<Wsola>),
}

impl Core {
    fn push(&mut self, input: &[&[f32]], out: &mut [Vec<f32>]) {
        match self {
            Core::V(v) => v.push(input, out),
            Core::W(w) => w.push(input, out),
        }
    }

    fn finish(&mut self, out: &mut [Vec<f32>]) {
        match self {
            Core::V(v) => v.finish(out),
            Core::W(w) => w.finish(out),
        }
    }
}

/// Changes duration by 1/`speed` and pitch by `pitch` (a ratio; 1 keeps
/// it), streaming. The output is exactly round(input length / speed)
/// samples.
pub struct Stretcher {
    ch: usize,
    speed: f64,
    core: Core,
    resampler: Option<Resampler>,
    tmp: Vec<Vec<f32>>,
    total_in: u64,
    emitted: u64,
}

impl Stretcher {
    /// `speed` and `pitch` must be positive; the stretch the core does is
    /// speed / pitch (within 1/8 to 4 is what is tested).
    pub fn new(channels: usize, rate: f64, speed: f64, pitch: f64, method: Method) -> Stretcher {
        let core_speed = speed / pitch;
        let core = match method {
            Method::Vocoder => Core::V(Box::new(Vocoder::new(channels, rate, core_speed))),
            Method::Wsola => Core::W(Box::new(Wsola::new(channels, rate, core_speed))),
        };
        let resampler = if (pitch - 1.0).abs() > 1e-9 {
            Some(Resampler::new(channels, pitch, 1.0, Quality::High))
        } else {
            None
        };
        Stretcher {
            ch: channels,
            speed,
            core,
            resampler,
            tmp: vec![Vec::new(); channels],
            total_in: 0,
            emitted: 0,
        }
    }

    pub fn channels(&self) -> usize {
        self.ch
    }

    /// Output samples for a whole input of `n` samples.
    pub fn output_len(&self, n: u64) -> u64 {
        (n as f64 / self.speed).round() as u64
    }

    pub fn push(&mut self, input: &[&[f32]], out: &mut [Vec<f32>]) {
        self.total_in += input.first().map_or(0, |c| c.len()) as u64;
        match &mut self.resampler {
            None => {
                let before = out[0].len();
                self.core.push(input, out);
                self.emitted += (out[0].len() - before) as u64;
            }
            Some(r) => {
                for t in &mut self.tmp {
                    t.clear();
                }
                self.core.push(input, &mut self.tmp);
                let before = out[0].len();
                let views: Vec<&[f32]> = self.tmp.iter().map(|t| &t[..]).collect();
                r.push(&views, out);
                self.emitted += (out[0].len() - before) as u64;
            }
        }
    }

    pub fn finish(&mut self, out: &mut [Vec<f32>]) {
        let target = self.output_len(self.total_in);
        let before: Vec<usize> = out.iter().map(|o| o.len()).collect();
        match &mut self.resampler {
            None => self.core.finish(out),
            Some(r) => {
                for t in &mut self.tmp {
                    t.clear();
                }
                self.core.finish(&mut self.tmp);
                let views: Vec<&[f32]> = self.tmp.iter().map(|t| &t[..]).collect();
                r.push(&views, out);
                r.finish(out);
            }
        }
        // Two roundings (stretch, then resample) can disagree with
        // round(n / speed) by a sample: settle it here.
        let made = (out[0].len() - before[0]) as u64;
        let want = target.saturating_sub(self.emitted);
        for o in out.iter_mut() {
            let start = o.len() - made as usize;
            o.resize(start + want as usize, 0.0);
        }
        self.emitted = target;
    }
}

/// Stretches whole channels at once.
pub fn stretch(
    input: &[&[f32]],
    rate: f64,
    speed: f64,
    pitch: f64,
    method: Method,
) -> Vec<Vec<f32>> {
    let mut s = Stretcher::new(input.len(), rate, speed, pitch, method);
    let n = input.first().map_or(0, |c| c.len());
    let cap = s.output_len(n as u64) as usize;
    let mut out: Vec<Vec<f32>> = (0..input.len()).map(|_| Vec::with_capacity(cap)).collect();
    s.push(input, &mut out);
    s.finish(&mut out);
    out
}
