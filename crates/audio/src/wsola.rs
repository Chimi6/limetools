//! WSOLA time-stretch (waveform-similarity overlap-add), streaming.
//!
//! Frames of 40 ms (Hann, 50 % overlap at the output) are taken from the
//! input near the position the speed maps each output frame to, shifted by
//! up to ±12 ms so that the start of each frame best continues the
//! waveform the previous frame left off with. Differences from the
//! textbook form, each for a measured reason:
//!
//! - **One shared search for all channels**, on their sum: every channel
//!   is cut at the same offsets, so the stereo image cannot smear or
//!   wander (a per-channel search, as in a naive implementation, shifts
//!   left and right independently).
//! - **Normalised cross-correlation** (divided by the candidate's energy),
//!   so a loud candidate does not win over a similar one.
//! - **Coarse-to-fine search**: the whole range at a quarter of the rate
//!   (on a triangle-filtered sum), then the three best coarse offsets
//!   refined at full rate. About 15 times less work than a full search,
//!   the same choices on music in practice.
//! - **No drift**: each frame's nominal position is computed from its index
//!   (round(n · hop · speed)), not accumulated, and the output length is
//!   exactly round(input length / speed).
//!
//! Studied: Verhelst & Roelands' WSOLA paper (ICASSP 1993), SoundTouch's
//! TDStretch (Olli Parviainen) and FFmpeg's atempo (Pavel Koshevoy).

use crate::window::{dot, energy};

/// A growing buffer addressed by absolute sample index.
pub(crate) struct Fifo {
    pub data: Vec<f32>,
    /// Absolute index of data[0].
    pub off: i64,
}

impl Fifo {
    pub fn new(off: i64) -> Fifo {
        Fifo {
            data: Vec::new(),
            off,
        }
    }

    /// One past the last absolute index held.
    pub fn end(&self) -> i64 {
        self.off + self.data.len() as i64
    }

    pub fn slice(&self, from: i64, len: usize) -> &[f32] {
        let s = (from - self.off) as usize;
        &self.data[s..s + len]
    }

    /// Forgets everything before `abs`, in big steps (only once the dead
    /// part outweighs the live one, so the copying stays linear overall).
    pub fn drop_before(&mut self, abs: i64) {
        let k = (abs - self.off).min(self.data.len() as i64);
        if k > 1 << 15 && k as usize >= self.data.len() / 2 {
            self.data.drain(..k as usize);
            self.off += k;
        }
    }
}

pub struct Wsola {
    ch: usize,
    speed: f64,
    hs: usize,
    w: usize,
    tol: usize,
    d: usize,
    win: Vec<f32>,
    tri: Vec<f32>,
    /// Inputs and their sum, at padded indices (real index + hs).
    inp: Vec<Fifo>,
    mix: Fifo,
    /// The decimated, filtered sum: dec[j] is around padded index j·d.
    dec: Fifo,
    /// Next decimated index to compute.
    dec_next: i64,
    ola: Vec<Vec<f32>>,
    n: u64,
    prev: i64,
    emitted: u64,
    total_in: u64,
    target: Option<u64>,
    // Attack detection on the sum, in blocks of about 5 ms.
    blk: usize,
    blk_fill: usize,
    blk_acc: f64,
    blk_hist: [f64; 3],
    level: f64,
    onsets: std::collections::VecDeque<i64>,
}

impl Wsola {
    pub fn new(channels: usize, rate: f64, speed: f64) -> Wsola {
        let hs = ((rate * 0.020).round() as usize).max(16);
        let w = 2 * hs;
        let tol = ((rate * 0.012).round() as usize).max(4);
        let d = ((rate / 11025.0).round() as usize).max(1);
        let win = (0..w)
            .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / w as f64).cos()) as f32)
            .collect();
        // Triangle of length 2d-1, sum 1: the box filter twice.
        let tri: Vec<f32> = (0..2 * d - 1)
            .map(|i| {
                (d - (i as i64 + 1 - d as i64).unsigned_abs() as usize) as f32 / (d * d) as f32
            })
            .collect();
        let mut s = Wsola {
            ch: channels,
            speed,
            hs,
            w,
            tol,
            d,
            win,
            tri,
            inp: (0..channels).map(|_| Fifo::new(0)).collect(),
            mix: Fifo::new(0),
            dec: Fifo::new(0),
            dec_next: 0,
            ola: vec![vec![0.0; w]; channels],
            n: 0,
            prev: 0,
            emitted: 0,
            total_in: 0,
            target: None,
            blk: ((rate * 0.005).round() as usize).max(8),
            blk_fill: 0,
            blk_acc: 0.0,
            blk_hist: [0.0; 3],
            level: 0.0,
            onsets: std::collections::VecDeque::new(),
        };
        // hs samples of silence before the input (and the output).
        let zeros = vec![0.0; hs];
        let pad: Vec<&[f32]> = (0..channels).map(|_| &zeros[..]).collect();
        s.append(&pad);
        s
    }

    /// Output samples for a whole input of `n` samples.
    pub fn output_len(&self, n: u64) -> u64 {
        (n as f64 / self.speed).round() as u64
    }

    fn append(&mut self, input: &[&[f32]]) {
        let n = input.first().map_or(0, |c| c.len());
        for (f, x) in self.inp.iter_mut().zip(input) {
            f.data.extend_from_slice(&x[..n]);
        }
        let start = self.mix.data.len();
        self.mix.data.resize(start + n, 0.0);
        for x in input {
            for (m, v) in self.mix.data[start..].iter_mut().zip(&x[..n]) {
                *m += v;
            }
        }
        self.detect_onsets(start);
        // Decimated sum: dec[j] = sum tri[i] mix[j d - (d-1) + i].
        let d = self.d as i64;
        let reach = d - 1;
        while self.dec_next * d + reach < self.mix.end() {
            let c = self.dec_next * d;
            let mut v = 0.0;
            for (i, t) in self.tri.iter().enumerate() {
                let a = c - reach + i as i64;
                if a >= self.mix.off {
                    v += t * self.mix.data[(a - self.mix.off) as usize];
                }
            }
            if self.dec.data.is_empty() {
                self.dec.off = self.dec_next;
            }
            self.dec.data.push(v);
            self.dec_next += 1;
        }
    }

    /// Marks attacks: a 5 ms block of the sum with four times the energy
    /// of each of the three before it, and not far below the running level.
    fn detect_onsets(&mut self, from: usize) {
        let (blk, off) = (self.blk, self.mix.off);
        for i in from..self.mix.data.len() {
            let v = self.mix.data[i] as f64;
            self.blk_acc += v * v;
            self.blk_fill += 1;
            if self.blk_fill == blk {
                let e = self.blk_acc / blk as f64;
                let before = self.blk_hist.iter().cloned().fold(0.0, f64::max);
                if e > 4.0 * before && e > 0.05 * self.level && e > 1e-9 {
                    self.onsets.push_back(off + i as i64 + 1 - blk as i64);
                }
                self.level = 0.995 * self.level + 0.005 * e;
                self.blk_hist = [self.blk_hist[1], self.blk_hist[2], e];
                self.blk_acc = 0.0;
                self.blk_fill = 0;
            }
        }
    }

    pub fn push(&mut self, input: &[&[f32]], out: &mut [Vec<f32>]) {
        self.total_in += input.first().map_or(0, |c| c.len()) as u64;
        self.append(input);
        self.run(out);
    }

    pub fn finish(&mut self, out: &mut [Vec<f32>]) {
        let target = self.output_len(self.total_in);
        self.target = Some(target);
        let zeros = vec![0.0; self.w + self.tol + 2 * self.d + 64];
        while self.emitted < target {
            let pad: Vec<&[f32]> = (0..self.ch).map(|_| &zeros[..]).collect();
            self.append(&pad);
            self.run(out);
        }
    }

    fn nominal(&self, n: u64) -> i64 {
        (n as f64 * self.hs as f64 * self.speed).round() as i64
    }

    fn run(&mut self, out: &mut [Vec<f32>]) {
        let (hs, w) = (self.hs, self.w);
        loop {
            if self.target.is_some_and(|t| self.emitted >= t) {
                return;
            }
            let nominal = self.nominal(self.n);
            let need = nominal + self.tol as i64 + w as i64 + 2 * self.d as i64;
            if need > self.mix.end()
                || (self.dec_next - 1) * (self.d as i64)
                    < nominal + self.tol as i64 + hs as i64 + 2 * self.d as i64
            {
                return;
            }
            let k = if self.n == 0 {
                nominal
            } else {
                self.next_start(nominal)
            };
            for (c, o) in self.ola.iter_mut().enumerate() {
                let x = self.inp[c].slice(k, w);
                for ((o, x), h) in o.iter_mut().zip(x).zip(&self.win) {
                    *o += x * h;
                }
            }
            self.prev = k;
            // Padded output [n hs, (n+1) hs) is complete; real = padded - hs.
            let first = self.n == 0;
            self.n += 1;
            if !first {
                let mut take = hs as u64;
                if let Some(t) = self.target {
                    take = take.min(t - self.emitted);
                }
                for (o, buf) in out.iter_mut().zip(&self.ola) {
                    o.extend_from_slice(&buf[..take as usize]);
                }
                self.emitted += take;
            }
            for o in &mut self.ola {
                o.copy_within(hs..w, 0);
                o[w - hs..].fill(0.0);
            }
            let keep = (self.nominal(self.n) - self.tol as i64 - 4 * self.d as i64).min(self.prev);
            for f in &mut self.inp {
                f.drop_before(keep);
            }
            self.mix.drop_before(keep);
            self.dec.drop_before(keep / self.d as i64 - 2);
        }
    }

    /// Where the next frame starts. Attacks get two rules, so that no
    /// attack is dropped or half-played when the speed goes up:
    ///
    /// - an attack in the previous frame's second half is completed: the
    ///   next frame continues the previous one exactly (any other cut
    ///   would play it twice, offset, at partial weight);
    /// - an attack not yet reached must land in the next frame's second
    ///   half (fully weighted once the first rule continues it), so the
    ///   search range is cut to put it there.
    ///
    /// Both apply when speeding up (slowing down never skips input, and
    /// measured better without them). The timing they cost is caught up
    /// by the next frames, whose search stays centred on the nominal
    /// position.
    fn next_start(&mut self, nominal: i64) -> i64 {
        let hs = self.hs as i64;
        let tol = self.tol as i64;
        while self
            .onsets
            .front()
            .is_some_and(|&o| o < self.prev + hs - self.blk as i64)
        {
            self.onsets.pop_front();
        }
        let (mut lo, mut hi) = (nominal - tol, nominal + tol);
        if self.speed > 1.0 {
            let natural = self.prev + hs;
            let guard = self.blk as i64;
            if self
                .onsets
                .iter()
                .any(|&o| o >= natural - guard && o < self.prev + 2 * hs)
            {
                return natural;
            }
            if let Some(&q) = self
                .onsets
                .iter()
                .find(|&&o| o >= self.prev + 2 * hs - guard)
            {
                hi = hi.min(q - hs);
                if hi < lo {
                    lo = (hi - tol).max(self.prev + 1);
                    hi = hi.max(lo);
                }
            }
        }
        self.search(nominal, lo, hi)
    }

    /// The input start in [lo, hi] whose first half best continues the
    /// previous frame.
    fn search(&self, nominal: i64, lo: i64, hi: i64) -> i64 {
        let hs = self.hs;
        let d = self.d as i64;
        let lo = lo.max(self.mix.off).max(0);
        let reference = self.prev + hs as i64;
        let r = self.mix.slice(reference, hs);
        if energy(r) < 1e-12 {
            return nominal;
        }
        // Coarse: decimated sum, every d-th offset.
        let lc = hs / self.d;
        let mut best = [(f32::MIN, nominal); 3];
        if self.d > 1 && lc >= 8 {
            let rc = (reference + d / 2).div_euclid(d);
            let e = reference - rc * d;
            let rd = self.dec.slice(rc, lc);
            let mut kc = (lo - e + d - 1).div_euclid(d).max(self.dec.off);
            while kc * d + e <= hi {
                let seg = self.dec.slice(kc, lc);
                let en = energy(seg);
                if en > 1e-12 {
                    let score = dot(seg, rd) / en.sqrt();
                    if score > best[2].0 {
                        best[2] = (score, kc * d + e);
                        best.sort_by(|a, b| b.0.total_cmp(&a.0));
                    }
                }
                kc += 1;
            }
        } else {
            best = [
                (0.0, (lo + hi) / 2),
                (f32::MIN, nominal),
                (f32::MIN, nominal),
            ];
        }
        // Fine: full rate around the coarse winners.
        let radius = if self.d > 1 && lc >= 8 {
            d
        } else {
            self.tol as i64
        };
        let mut pick = (f32::MIN, nominal);
        let mut tried: [(i64, i64); 3] = [(1, 0); 3];
        for (slot, &(score, centre)) in best.iter().enumerate() {
            if score == f32::MIN {
                continue;
            }
            let a = (centre - radius).max(lo);
            let b = (centre + radius).min(hi);
            for k in a..=b {
                if tried[..slot].iter().any(|&(x, y)| k >= x && k <= y) {
                    continue;
                }
                let seg = self.mix.slice(k, hs);
                let en = energy(seg);
                if en > 1e-12 {
                    let s = dot(seg, r) / en.sqrt();
                    if s > pick.0 {
                        pick = (s, k);
                    }
                }
            }
            tried[slot] = (a, b);
        }
        pick.1
    }
}
