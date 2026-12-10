//! Waveform peaks: min/max per bin, streaming, with a mipmap pyramid for
//! zoomable timelines (level 0 at `bin` samples a pair, each next level
//! twice as coarse, down to a single pair), or exactly `bins` pairs for a
//! fixed-width drawing.

/// Streaming min/max over bins of `bin` samples, per channel.
pub struct Peaks {
    bin: usize,
    fill: usize,
    cur: Vec<(f32, f32)>,
    /// Level 0, per channel: [min0, max0, min1, max1, …].
    level0: Vec<Vec<f32>>,
}

impl Peaks {
    pub fn new(channels: usize, bin: usize) -> Peaks {
        Peaks {
            bin: bin.max(1),
            fill: 0,
            cur: vec![(f32::INFINITY, f32::NEG_INFINITY); channels],
            level0: vec![Vec::new(); channels],
        }
    }

    pub fn push(&mut self, input: &[&[f32]]) {
        let n = input.first().map_or(0, |c| c.len());
        let mut i = 0;
        while i < n {
            let take = (self.bin - self.fill).min(n - i);
            for (c, x) in input.iter().enumerate() {
                let (mut lo, mut hi) = self.cur[c];
                for &v in &x[i..i + take] {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                self.cur[c] = (lo, hi);
            }
            self.fill += take;
            i += take;
            if self.fill == self.bin {
                self.close();
            }
        }
    }

    fn close(&mut self) {
        for (c, l) in self.level0.iter_mut().enumerate() {
            let (lo, hi) = self.cur[c];
            l.push(lo);
            l.push(hi);
            self.cur[c] = (f32::INFINITY, f32::NEG_INFINITY);
        }
        self.fill = 0;
    }

    /// Closes the last partial bin and builds the pyramid:
    /// `levels[l][channel] = [min, max, …]` with bin · 2^l samples a pair.
    pub fn finish(mut self) -> Vec<Vec<Vec<f32>>> {
        if self.fill > 0 {
            self.close();
        }
        let mut levels = vec![self.level0];
        while levels
            .last()
            .is_some_and(|l| l.first().is_some_and(|c| c.len() > 2))
        {
            let prev = levels.last().map_or(&[][..], |v| &v[..]);
            let next: Vec<Vec<f32>> = prev
                .iter()
                .map(|c| {
                    c.chunks(4)
                        .flat_map(|q| {
                            if q.len() == 4 {
                                [q[0].min(q[2]), q[1].max(q[3])]
                            } else {
                                [q[0], q[1]]
                            }
                        })
                        .collect()
                })
                .collect();
            levels.push(next);
        }
        levels
    }
}

/// Exactly `bins` min/max pairs per channel over the whole signal (bin b
/// covers samples floor(b n / bins) up to floor((b+1) n / bins)).
pub fn peaks_fixed(input: &[&[f32]], bins: usize) -> Vec<Vec<f32>> {
    let n = input.first().map_or(0, |c| c.len());
    input
        .iter()
        .map(|x| {
            let mut out = Vec::with_capacity(2 * bins);
            for b in 0..bins {
                let a = b * n / bins;
                let e = ((b + 1) * n / bins).max(a + 1).min(n);
                let (mut lo, mut hi) = (0.0f32, 0.0f32);
                if a < n {
                    lo = f32::INFINITY;
                    hi = f32::NEG_INFINITY;
                    for &v in &x[a..e] {
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
                out.push(lo);
                out.push(hi);
            }
            out
        })
        .collect()
}
