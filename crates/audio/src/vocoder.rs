//! Phase-vocoder time-stretch with peak-locked phases and group-delay
//! integration, streaming, phase-coherent across channels.
//!
//! A phase vocoder keeps each frame's magnitude spectrum and must invent
//! the output phases. Classic vocoders advance each bin's phase by its own
//! frequency, which loses the phase relations between bins ("phasiness":
//! a washed-out, reverberant sound, smeared attacks). Laroche & Dolson's
//! identity phase locking ties the bins around each spectral peak to the
//! peak; phase-gradient heap integration (Průša & Holighaus) integrates
//! the phase along frequency with each bin's group delay. This vocoder
//! combines the two in linear time:
//!
//! - each **peak**'s phase advances by its measured instantaneous
//!   frequency over the hop (trapezoid rule between the two frames);
//! - at an **onset** (the peak's bin is 10 dB louder than a hop ago, or was
//!   silent) the peak restarts from its analysis phase, so attacks keep
//!   their shape instead of being smeared by the old phases;
//! - the bins around a peak, out to the lowest bin between it and the next
//!   peak, take their phase from the peak through the **group delay**
//!   (Ψ(m±1) = Ψ(m) ∓ Δω (τ(m) + τ(m±1)) / 2), which keeps each partial's
//!   shape and an attack's alignment across frequency.
//!
//! Measured on music against a full heap integration (bench, 2026-12):
//! the same spectral distance within ±0.2 dB, twice as fast.
//!
//! The derivatives are measured exactly rather than estimated from
//! magnitudes: transforms with the Hann window h, its derivative h' and
//! the time-weighted t·h (the reassignment identities: ω̂ = ω − Im(X_h'/X_h),
//! τ̂ = Re(X_th/X_h)). Real frames are transformed two at a time, one
//! complex FFT each.
//!
//! **Channels.** The derivatives come from the channels' sum, the
//! integrated phase Ψ belongs to the sum, and each channel's bin is
//! rotated by Ψ − arg(sum): every channel moves by the same phase, so the
//! inter-channel phase and level differences (the stereo image) are those
//! of the input. Where the channels cancel in the sum, the louder channel
//! is the reference.
//!
//! Frames of about 93 ms (4096 points at 44.1/48 kHz), output hop a
//! quarter of that. Bins 100 dB below the frame's strongest keep their
//! analysis phase.
//!
//! Studied: Laroche & Dolson, "Improved phase vocoder time-scale
//! modification of audio" (1999); Průša & Holighaus, "Phase vocoder done
//! right" (EUSIPCO 2017) and real-time PGHI (2016); Auger & Flandrin on
//! reassignment; Rubber Band's R2 and R3 engines (Chris Cannam) for channel
//! handling and onset phase reset; Driedger & Müller's TSM review (2016).

use crate::fastmath::{sincos, wrap};
use crate::fft::{Fft, join_pair, split_pair};
use crate::window::centred_hann;
use crate::wsola::Fifo;

pub struct Vocoder {
    ch: usize,
    speed: f64,
    n: usize,
    hs: usize,
    bins: usize,
    fft: Fft,
    h: Vec<f32>,
    dh: Vec<f32>,
    th: Vec<f32>,
    scale: f32,
    inp: Vec<Fifo>,
    total_in: u64,
    finished: bool,
    frame: i64,
    /// Half spectra of h·x for each channel, then h'·sum and t·h·sum.
    spec_re: Vec<Vec<f32>>,
    spec_im: Vec<Vec<f32>>,
    /// The frame (unwindowed, circularly centred) of each channel, and
    /// their sum.
    raw: Vec<Vec<f32>>,
    mix: Vec<f32>,
    dummy_re: Vec<f32>,
    dummy_im: Vec<f32>,
    zr: Vec<f32>,
    zi: Vec<f32>,
    // per-bin state
    omega: Vec<f32>,
    tau: Vec<f32>,
    energy: Vec<f32>,
    psi: Vec<f32>,
    ref_re: Vec<f32>,
    ref_im: Vec<f32>,
    prev_omega: Vec<f32>,
    prev_psi: Vec<f32>,
    prev_energy: Vec<f32>,
    prev_sig: Vec<bool>,
    sig: Vec<bool>,
    peaks: Vec<u32>,
    rot_re: Vec<f32>,
    rot_im: Vec<f32>,
    ola: Vec<Vec<f32>>,
    emitted: u64,
    target: Option<u64>,
}

/// The frame length for a rate: the power of two nearest 93 ms (4096 at
/// 44.1 and 48 kHz). Measured against 46 ms on music: closer spectra
/// (bench/audio_compare.py), at the cost of softer attacks.
pub fn frame_size(rate: f64) -> usize {
    let ideal = (rate * 0.0928).max(64.0);
    1usize << (ideal.log2().round() as u32)
}

impl Vocoder {
    pub fn new(channels: usize, rate: f64, speed: f64) -> Vocoder {
        Vocoder::with_frame(channels, speed, frame_size(rate), 4)
    }

    /// `n` points per frame, `n / redundancy` output hop.
    pub fn with_frame(channels: usize, speed: f64, n: usize, redundancy: usize) -> Vocoder {
        let hs = n / redundancy;
        let bins = n / 2 + 1;
        let (h, dh, th) = centred_hann(n);
        // Hann² summed over hops of n/r is 3r/8; the inverse FFT is
        // unscaled (×n).
        let scale = 1.0 / (n as f32 * 3.0 * redundancy as f32 / 8.0);
        let signals = channels + 2;
        let first = -(redundancy as i64 / 2) + 1;
        Vocoder {
            ch: channels,
            speed,
            n,
            hs,
            bins,
            fft: Fft::new(n),
            h,
            dh,
            th,
            scale,
            inp: (0..channels).map(|_| Fifo::new(0)).collect(),
            total_in: 0,
            finished: false,
            frame: first,
            spec_re: vec![vec![0.0; bins]; signals],
            spec_im: vec![vec![0.0; bins]; signals],
            raw: vec![vec![0.0; n]; channels],
            mix: vec![0.0; n],
            dummy_re: vec![0.0; bins],
            dummy_im: vec![0.0; bins],
            zr: vec![0.0; n],
            zi: vec![0.0; n],
            omega: vec![0.0; bins],
            tau: vec![0.0; bins],
            energy: vec![0.0; bins],
            psi: vec![0.0; bins],
            ref_re: vec![0.0; bins],
            ref_im: vec![0.0; bins],
            prev_omega: vec![0.0; bins],
            prev_psi: vec![0.0; bins],
            prev_energy: vec![0.0; bins],
            prev_sig: vec![false; bins],
            sig: vec![false; bins],
            peaks: Vec::with_capacity(bins),
            rot_re: vec![0.0; bins],
            rot_im: vec![0.0; bins],
            ola: vec![vec![0.0; n]; channels],
            emitted: 0,
            target: None,
        }
    }

    pub fn output_len(&self, n: u64) -> u64 {
        (n as f64 / self.speed).round() as u64
    }

    pub fn push(&mut self, input: &[&[f32]], out: &mut [Vec<f32>]) {
        let n = input.first().map_or(0, |c| c.len());
        for (f, x) in self.inp.iter_mut().zip(input) {
            f.data.extend_from_slice(&x[..n]);
        }
        self.total_in += n as u64;
        self.run(out);
    }

    pub fn finish(&mut self, out: &mut [Vec<f32>]) {
        self.finished = true;
        self.target = Some(self.output_len(self.total_in));
        self.run(out);
    }

    fn centre_in(&self, frame: i64) -> i64 {
        (frame as f64 * self.hs as f64 * self.speed).round() as i64
    }

    fn run(&mut self, out: &mut [Vec<f32>]) {
        let half = (self.n / 2) as i64;
        loop {
            if self.target.is_some_and(|t| self.emitted >= t) {
                return;
            }
            let a = self.centre_in(self.frame);
            if !self.finished && a + half > self.total_in as i64 {
                return;
            }
            self.analyse(a);
            self.integrate();
            self.synthesise();
            // Output [o - n/2, o - n/2 + hs) is complete, o = frame · hs.
            let start = self.frame * self.hs as i64 - half;
            for i in 0..self.hs {
                let t = start + i as i64;
                if t < 0 {
                    continue;
                }
                if self.target.is_some_and(|tg| self.emitted >= tg) {
                    break;
                }
                for (o, buf) in out.iter_mut().zip(&self.ola) {
                    o.push(buf[i]);
                }
                self.emitted += 1;
            }
            let (n, hs) = (self.n, self.hs);
            for o in &mut self.ola {
                o.copy_within(hs..n, 0);
                o[n - hs..].fill(0.0);
            }
            self.frame += 1;
            let next = self.centre_in(self.frame) - half;
            for f in &mut self.inp {
                f.drop_before(next);
            }
        }
    }

    /// Windows the frame centred on input sample `a`: each channel by h,
    /// their sum by h' and t·h, and transforms them two real frames per
    /// complex FFT.
    fn analyse(&mut self, a: i64) {
        let n = self.n;
        let half = n / 2;
        let ch = self.ch;
        for c in 0..ch {
            let f = &self.inp[c];
            let raw = &mut self.raw[c];
            // Circular frame: raw[k] = x[a + k] for k < n/2, x[a + k - n] after.
            let lo = a - half as i64;
            if lo >= f.off && lo + n as i64 <= f.end() {
                let x = f.slice(lo, n);
                raw[..half].copy_from_slice(&x[half..]);
                raw[half..].copy_from_slice(&x[..half]);
            } else {
                for (k, r) in raw.iter_mut().enumerate() {
                    let j = if k < half {
                        a + k as i64
                    } else {
                        a + k as i64 - n as i64
                    };
                    *r = if j >= f.off && j < f.end() {
                        f.data[(j - f.off) as usize]
                    } else {
                        0.0
                    };
                }
            }
        }
        self.mix.copy_from_slice(&self.raw[0]);
        for r in &self.raw[1..] {
            for (m, v) in self.mix.iter_mut().zip(r) {
                *m += v;
            }
        }
        let signals = ch + 2;
        let mut s = 0;
        while s < signals {
            for (slot, dst) in [(s, &mut self.zr), (s + 1, &mut self.zi)] {
                if slot >= signals {
                    dst.fill(0.0);
                    continue;
                }
                let (src, win) = if slot < ch {
                    (&self.raw[slot], &self.h)
                } else if slot == ch {
                    (&self.mix, &self.dh)
                } else {
                    (&self.mix, &self.th)
                };
                for ((d, x), w) in dst.iter_mut().zip(src).zip(win) {
                    *d = x * w;
                }
            }
            self.fft.forward(&mut self.zr, &mut self.zi);
            let (lo, hi) = self.spec_re.split_at_mut(s + 1);
            let (lo_i, hi_i) = self.spec_im.split_at_mut(s + 1);
            if s + 1 < signals {
                split_pair(
                    &self.zr,
                    &self.zi,
                    (&mut lo[s], &mut lo_i[s]),
                    (&mut hi[0], &mut hi_i[0]),
                );
            } else {
                split_pair(
                    &self.zr,
                    &self.zi,
                    (&mut lo[s], &mut lo_i[s]),
                    (&mut self.dummy_re, &mut self.dummy_im),
                );
            }
            s += 2;
        }
        // The sum's spectrum (by linearity), every channel's energy.
        let bins = self.bins;
        self.ref_re.copy_from_slice(&self.spec_re[0]);
        self.ref_im.copy_from_slice(&self.spec_im[0]);
        for (e, (r, i)) in self
            .energy
            .iter_mut()
            .zip(self.spec_re[0].iter().zip(&self.spec_im[0]))
        {
            *e = r * r + i * i;
        }
        for c in 1..ch {
            for m in 0..bins {
                let (r, i) = (self.spec_re[c][m], self.spec_im[c][m]);
                self.ref_re[m] += r;
                self.ref_im[m] += i;
                self.energy[m] += r * r + i * i;
            }
        }
        // Instantaneous frequency (as the deviation from the bin's centre,
        // rad/sample: the centre's own advance over a hop is a whole
        // fraction of a turn, added exactly in `integrate`) and group
        // delay of the sum, where the sum carries the signal.
        let (dr, di) = (&self.spec_re[ch], &self.spec_im[ch]);
        let (tr, ti) = (&self.spec_re[ch + 1], &self.spec_im[ch + 1]);
        let share = if ch == 1 { 0.0 } else { 0.05 };
        for m in 0..bins {
            let (xr, xi) = (self.ref_re[m], self.ref_im[m]);
            let em = xr * xr + xi * xi;
            if em > share * self.energy[m] && em > 1e-30 {
                self.omega[m] = -(di[m] * xr - dr[m] * xi) / em;
                self.tau[m] = (tr[m] * xr + ti[m] * xi) / em;
            } else {
                self.omega[m] = 0.0;
                self.tau[m] = 0.0;
            }
        }
        // Where the channels cancel in the sum (anti-phase content), the
        // louder channel is the phase reference instead.
        if ch > 1 {
            for m in 0..bins {
                let r2 = self.ref_re[m] * self.ref_re[m] + self.ref_im[m] * self.ref_im[m];
                if r2 < share * self.energy[m] {
                    let mut best = (0.0, 0);
                    for c in 0..ch {
                        let (xr, xi) = (self.spec_re[c][m], self.spec_im[c][m]);
                        let p = xr * xr + xi * xi;
                        if p > best.0 {
                            best = (p, c);
                        }
                    }
                    self.ref_re[m] = self.spec_re[best.1][m];
                    self.ref_im[m] = self.spec_im[best.1][m];
                }
            }
        }
    }

    /// Peak-locked integration with group delay: the phase of each
    /// spectral peak advances by its instantaneous frequency (or, at an
    /// onset, restarts from the analysis phase), and the bins around it
    /// take their phase from it through the group delay, out to the
    /// lowest bin between it and the next peak. The same result as heap
    /// integration where partials are well separated, in linear time.
    fn integrate(&mut self) {
        let bins = self.bins;
        let hs = self.hs as f32;
        let dw = 2.0 * std::f32::consts::PI / self.n as f32;
        let redundancy = self.n / self.hs;
        let turn = 2.0 * std::f32::consts::PI / redundancy as f32;
        let max = self.energy.iter().cloned().fold(0.0f32, f32::max);
        let floor = max * 1e-10;
        for m in 0..bins {
            self.sig[m] = self.energy[m] > floor && max > 0.0;
        }
        let e = &self.energy;
        self.peaks.clear();
        for m in 0..bins {
            let left = if m > 0 { e[m - 1] } else { -1.0 };
            let right = if m + 1 < bins { e[m + 1] } else { -1.0 };
            if self.sig[m] && e[m] >= left && e[m] > right {
                self.peaks.push(m as u32);
            }
        }
        if self.peaks.is_empty() {
            self.peaks.push(0);
        }
        // An onset: 10 dB more energy than the same bin a hop ago.
        let onset_ratio = 10.0;
        for &p in &self.peaks {
            let m = p as usize;
            let grew = self.energy[m] > onset_ratio * self.prev_energy[m];
            self.psi[m] = if grew || !self.prev_sig[m] {
                self.ref_im[m].atan2(self.ref_re[m])
            } else {
                let centre = (m % redundancy) as f32 * turn;
                self.prev_psi[m] + centre + hs * 0.5 * (self.prev_omega[m] + self.omega[m])
            };
        }
        // Outward from each peak to the trough before the next.
        let np = self.peaks.len();
        for k in 0..np {
            let p = self.peaks[k] as usize;
            let lo_end = if k == 0 {
                0
            } else {
                self.trough(self.peaks[k - 1] as usize, p) + 1
            };
            let hi_end = if k + 1 == np {
                bins - 1
            } else {
                self.trough(p, self.peaks[k + 1] as usize)
            };
            let mut m = p;
            while m < hi_end {
                self.psi[m + 1] = self.psi[m] - dw * 0.5 * (self.tau[m] + self.tau[m + 1]);
                m += 1;
            }
            let mut m = p;
            while m > lo_end {
                self.psi[m - 1] = self.psi[m] + dw * 0.5 * (self.tau[m] + self.tau[m - 1]);
                m -= 1;
            }
        }
        self.rotations();
    }

    /// The bin of least energy in (a, b).
    fn trough(&self, a: usize, b: usize) -> usize {
        let mut t = a + 1;
        for m in a + 1..b {
            if self.energy[m] < self.energy[t] {
                t = m;
            }
        }
        t.min(b - 1).max(a)
    }

    fn rotations(&mut self) {
        let bins = self.bins;
        // Rotation per bin: e^{iΨ} · conj(ref)/|ref|, or none.
        for m in 0..bins {
            if self.sig[m] {
                let psi = wrap(self.psi[m]);
                self.psi[m] = psi;
                let (s, c) = sincos(psi);
                let (rr, ri) = (self.ref_re[m], self.ref_im[m]);
                let mag = (rr * rr + ri * ri).sqrt();
                if mag > 0.0 {
                    let (ur, ui) = (rr / mag, -ri / mag);
                    self.rot_re[m] = c * ur - s * ui;
                    self.rot_im[m] = c * ui + s * ur;
                } else {
                    self.rot_re[m] = c;
                    self.rot_im[m] = s;
                }
            } else {
                self.rot_re[m] = 1.0;
                self.rot_im[m] = 0.0;
            }
        }
        // DC and Nyquist are real in a real signal: they keep their phase
        // (any other rotation would leak between the channels that share a
        // transform).
        for m in [0, bins - 1] {
            self.rot_re[m] = 1.0;
            self.rot_im[m] = 0.0;
        }
        std::mem::swap(&mut self.prev_omega, &mut self.omega);
        std::mem::swap(&mut self.prev_psi, &mut self.psi);
        std::mem::swap(&mut self.prev_energy, &mut self.energy);
        std::mem::swap(&mut self.prev_sig, &mut self.sig);
    }

    /// Rotates each channel's spectrum, inverse-transforms two channels at
    /// a time and overlap-adds with the synthesis window.
    fn synthesise(&mut self) {
        let n = self.n;
        let half = n / 2;
        let mut c = 0;
        while c < self.ch {
            let pair = c + 1 < self.ch;
            for cc in c..(c + 2).min(self.ch) {
                let (re, im) = (&mut self.spec_re[cc], &mut self.spec_im[cc]);
                for (((r, i), ur), ui) in re
                    .iter_mut()
                    .zip(im.iter_mut())
                    .zip(&self.rot_re)
                    .zip(&self.rot_im)
                {
                    let (xr, xi) = (*r, *i);
                    *r = xr * ur - xi * ui;
                    *i = xr * ui + xi * ur;
                }
            }
            if pair {
                join_pair(
                    (&self.spec_re[c], &self.spec_im[c]),
                    (&self.spec_re[c + 1], &self.spec_im[c + 1]),
                    &mut self.zr,
                    &mut self.zi,
                );
            } else {
                self.dummy_re.fill(0.0);
                self.dummy_im.fill(0.0);
                join_pair(
                    (&self.spec_re[c], &self.spec_im[c]),
                    (&self.dummy_re, &self.dummy_im),
                    &mut self.zr,
                    &mut self.zi,
                );
            }
            self.fft.inverse(&mut self.zr, &mut self.zi);
            // ola[i] is output o - n/2 + i; circular index k = i + n/2 (mod n).
            for (cc, z) in [(c, &self.zr), (c + 1, &self.zi)] {
                if cc >= self.ch {
                    continue;
                }
                let o = &mut self.ola[cc];
                let s = self.scale;
                let (o_lo, o_hi) = o.split_at_mut(half);
                for ((o, z), h) in o_lo.iter_mut().zip(&z[half..]).zip(&self.h[half..]) {
                    *o += z * h * s;
                }
                for ((o, z), h) in o_hi.iter_mut().zip(&z[..half]).zip(&self.h[..half]) {
                    *o += z * h * s;
                }
            }
            c += 2;
        }
    }
}
