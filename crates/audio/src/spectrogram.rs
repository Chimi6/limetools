//! Spectrograms: a streaming STFT that keeps one byte per cell.
//!
//! The layout and the bytes are LimeKit's (`lib/spectrogram.ts`, which
//! this replaces): a periodic Hann window of `fft_size` points (about
//! 40 ms) every `hop` frames (a quarter of the window); columns of
//! `frames_per_column` frames, each the mean power of every FFT frame that
//! starts inside it, so that a long file fits in `max_columns` columns
//! (16384 by default) with nothing between columns skipped, only
//! averaged. When a column averages sixteen or more frames the hop is half
//! the window (Hann at 50 % overlap still weighs every sample the same).
//! Channels' powers are averaged. A cell is dB relative to a full-scale
//! sine in its bin, from [`DB_FLOOR`] (byte 0, also silence) up in
//! [`DB_STEP`] steps to byte 255 at 0 dB.
//!
//! The real frames are transformed two at a time, one complex FFT of
//! `a + i b`: the two channels of a stereo frame, or consecutive frames of
//! a mono one. The pairs are formed within each column, so a column comes
//! out the same whether it is built in a stream ([`SpectrogramBuilder`])
//! or recomputed on its own ([`columns`]).

use crate::fft::Fft;
use crate::spectral::Source;
use std::f64::consts::PI;

/// Level of byte 0 (and anything quieter, and digital silence), dB.
pub const DB_FLOOR: f64 = -140.0;
/// dB per byte step: 255 steps from the floor to 0 dB.
pub const DB_STEP: f64 = -DB_FLOOR / 255.0;
/// Columns a spectrogram is held to by default.
pub const DEFAULT_MAX_COLUMNS: usize = 16384;

/// A cell's byte as dB.
pub fn cell_db(byte: u8) -> f64 {
    DB_FLOOR + byte as f64 * DB_STEP
}

/// dB as a cell's byte (clamped to 0..=255).
pub fn db_cell(db: f64) -> u8 {
    if db.is_nan() || db <= DB_FLOOR {
        return 0;
    }
    let v = ((db - DB_FLOOR) / DB_STEP + 0.5).floor();
    v.min(255.0) as u8
}

/// How a spectrogram is cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub sample_rate: f64,
    /// FFT size, points (a power of two).
    pub fft_size: usize,
    /// Frames between FFT frames.
    pub hop: usize,
    /// Frames a column covers (a multiple of `hop`).
    pub frames_per_column: usize,
}

impl Layout {
    /// The layout for about `expected_frames` frames. `fft_size` defaults
    /// to [`default_fft_size`](crate::spectral::default_fft_size), `hop` to
    /// a quarter of it (a half once a column averages sixteen frames), and
    /// `max_columns` to 16384. A given `hop` is kept as it is.
    pub fn new(
        sample_rate: f64,
        expected_frames: u64,
        fft_size: Option<usize>,
        hop: Option<usize>,
        max_columns: Option<usize>,
    ) -> Layout {
        let fft_size = fft_size.unwrap_or_else(|| crate::spectral::default_fft_size(sample_rate));
        let max_columns = max_columns.unwrap_or(DEFAULT_MAX_COLUMNS).max(1) as u64;
        let per = |hop: usize| (expected_frames.div_ceil(hop as u64).div_ceil(max_columns)).max(1);
        let (hop, per_column) = match hop {
            Some(h) => (h.max(1), per(h.max(1))),
            None => {
                let h = fft_size / 4;
                let p = per(h);
                if p >= 16 {
                    (fft_size / 2, p.div_ceil(2))
                } else {
                    (h, p)
                }
            }
        };
        Layout {
            sample_rate,
            fft_size,
            hop,
            frames_per_column: hop * per_column as usize,
        }
    }

    /// fft_size / 2 + 1 (0 Hz to Nyquist).
    pub fn bins(&self) -> usize {
        self.fft_size / 2 + 1
    }

    /// Columns in a spectrogram of `frames` frames.
    pub fn columns_for(&self, frames: u64) -> usize {
        frames.div_ceil(self.frames_per_column as u64) as usize
    }
}

/// A finished spectrogram.
#[derive(Clone, Debug)]
pub struct Spectrogram {
    pub layout: Layout,
    pub bins: usize,
    pub columns: usize,
    /// Frames analysed.
    pub frames: u64,
    /// Column-major: cell (column c, bin b) is `data[c * bins + b]`.
    pub data: Vec<u8>,
}

/// The FFT, the column being summed and the byte thresholds.
struct Columns {
    layout: Layout,
    ch: usize,
    fft: Fft,
    win: Vec<f32>,
    zr: Vec<f32>,
    zi: Vec<f32>,
    pow: Vec<f32>,
    /// A windowed signal is waiting in `zr` for a partner.
    pending: bool,
    acc: Vec<f64>,
    acc_frames: usize,
    column: usize,
    /// Power of a full-scale sine in its bin, times the channel count.
    reference: f64,
    /// thr[v]: the least power (re full scale) that reads byte v.
    thr: [f64; 256],
}

impl Columns {
    fn new(layout: Layout, channels: usize) -> Columns {
        let n = layout.fft_size;
        assert!(
            n.is_power_of_two() && n >= 16,
            "FFT size must be a power of two, at least 16"
        );
        let win = (0..n)
            .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()) as f32)
            .collect();
        let mut thr = [f64::NEG_INFINITY; 256];
        for (v, t) in thr.iter_mut().enumerate().skip(1) {
            *t = 10f64.powf((DB_FLOOR + (v as f64 - 0.5) * DB_STEP) / 10.0);
        }
        Columns {
            layout,
            ch: channels,
            fft: Fft::new(n),
            win,
            zr: vec![0.0; n],
            zi: vec![0.0; n],
            pow: vec![0.0; n],
            pending: false,
            acc: vec![0.0; layout.bins()],
            acc_frames: 0,
            column: 0,
            // Hann's coherent gain is 1/2: a unit sine peaks at n/4.
            reference: (n as f64 / 4.0).powi(2) * channels as f64,
            thr,
        }
    }

    /// One FFT frame starting at `start`; `frame(c)` fills channel c's
    /// samples. Closes the previous column into `out` when this frame
    /// starts a new one.
    fn frame(&mut self, start: u64, mut fill: impl FnMut(usize, &mut [f32]), out: &mut Vec<u8>) {
        let column = (start / self.layout.frames_per_column as u64) as usize;
        if column != self.column && self.acc_frames > 0 {
            self.close(out);
        }
        self.column = column;
        for c in 0..self.ch {
            let dst = if self.pending {
                &mut self.zi
            } else {
                &mut self.zr
            };
            fill(c, dst);
            for (x, &w) in dst.iter_mut().zip(&self.win) {
                *x *= w;
            }
            if self.pending {
                self.transform();
            } else {
                self.pending = true;
            }
        }
        self.acc_frames += 1;
    }

    /// The pair waiting (or one signal, with a zero partner) into `acc`:
    /// the two spectra's powers add up to (|Z[k]|² + |Z[n-k]|²) / 2.
    fn transform(&mut self) {
        if !self.pending {
            return;
        }
        let n = self.layout.fft_size;
        self.fft.forward(&mut self.zr, &mut self.zi);
        for ((p, &r), &i) in self.pow.iter_mut().zip(&self.zr).zip(&self.zi) {
            *p = r * r + i * i;
        }
        let bins = self.acc.len();
        self.acc[0] += self.pow[0] as f64;
        for k in 1..bins {
            let j = (n - k) & (n - 1);
            self.acc[k] += (0.5 * (self.pow[k] + self.pow[j])) as f64;
        }
        self.zi.fill(0.0);
        self.pending = false;
    }

    /// Writes the column being summed as bytes at its place in `out`.
    fn close(&mut self, out: &mut Vec<u8>) {
        self.transform();
        let bins = self.acc.len();
        let row = self.column * bins;
        if out.len() < row + bins {
            out.resize(row + bins, 0);
        }
        let scale = 1.0 / (self.acc_frames as f64 * self.reference);
        let thr = &self.thr;
        for (o, a) in out[row..row + bins].iter_mut().zip(self.acc.iter_mut()) {
            *o = byte_of(*a * scale, thr);
            *a = 0.0;
        }
        self.acc_frames = 0;
    }
}

/// The byte whose range holds power `p` (re full scale): a branch-free
/// binary search of the thresholds, which are where 10 log10(p) rounds to
/// the next byte.
#[inline(always)]
fn byte_of(p: f64, thr: &[f64; 256]) -> u8 {
    let mut v = 0usize;
    for step in [128, 64, 32, 16, 8, 4, 2, 1] {
        if p >= thr[v + step] {
            v += step;
        }
    }
    v as u8
}

/// A spectrogram built a chunk at a time: [`push`](Self::push) planar
/// chunks of any length, then [`finish`](Self::finish).
pub struct SpectrogramBuilder {
    cols: Columns,
    /// Samples from `base` on, per channel.
    buf: Vec<Vec<f32>>,
    base: u64,
    /// Where the next FFT frame starts.
    next: u64,
    total: u64,
    data: Vec<u8>,
}

impl SpectrogramBuilder {
    pub fn new(channels: usize, layout: Layout) -> SpectrogramBuilder {
        let ch = channels.max(1);
        SpectrogramBuilder {
            cols: Columns::new(layout, ch),
            buf: vec![Vec::new(); ch],
            base: 0,
            next: 0,
            total: 0,
            data: Vec::new(),
        }
    }

    pub fn layout(&self) -> Layout {
        self.cols.layout
    }

    /// Frames received so far.
    pub fn frames(&self) -> u64 {
        self.total
    }

    pub fn push(&mut self, chunk: &[&[f32]]) {
        let n = chunk.first().map_or(0, |c| c.len());
        if n == 0 {
            return;
        }
        for (c, b) in self.buf.iter_mut().enumerate() {
            b.extend_from_slice(chunk[c.min(chunk.len() - 1)]);
        }
        self.total += n as u64;
        self.drain();
    }

    fn drain(&mut self) {
        let size = self.cols.layout.fft_size as u64;
        let hop = self.cols.layout.hop as u64;
        let end = self.base + self.buf[0].len() as u64;
        while self.next + size <= end && self.next < self.total {
            let at = (self.next - self.base) as usize;
            let buf = &self.buf;
            self.cols.frame(
                self.next,
                |c, dst| dst.copy_from_slice(&buf[c][at..at + dst.len()]),
                &mut self.data,
            );
            self.next += hop;
        }
        // Drop what no frame needs any more.
        let used = (self.next.min(end) - self.base) as usize;
        if used > 0 && used * 2 >= self.buf[0].len() {
            for b in &mut self.buf {
                b.drain(..used);
            }
            self.base += used as u64;
        }
    }

    /// Ends the stream: every frame starting before the end, padded with
    /// silence, then the last column.
    pub fn finish(mut self) -> Spectrogram {
        let size = self.cols.layout.fft_size;
        let hop = self.cols.layout.hop as u64;
        while self.next < self.total {
            let at = (self.next - self.base) as usize;
            let buf = &self.buf;
            self.cols.frame(
                self.next,
                |c, dst| {
                    let have = buf[c].len().saturating_sub(at).min(size);
                    dst[..have].copy_from_slice(&buf[c][at..at + have]);
                    dst[have..].fill(0.0);
                },
                &mut self.data,
            );
            self.next += hop;
        }
        if self.cols.acc_frames > 0 {
            self.cols.close(&mut self.data);
        }
        let layout = self.cols.layout;
        let bins = layout.bins();
        let columns = layout.columns_for(self.total);
        self.data.resize(columns * bins, 0);
        Spectrogram {
            layout,
            bins,
            columns,
            frames: self.total,
            data: self.data,
        }
    }
}

/// The columns that frames [start, end) of a `total`-frame signal fall in
/// or reach (a frame reaches `fft_size` frames on from its start): the
/// ones to recompute after those frames change.
pub fn columns_touched(layout: &Layout, total: u64, start: u64, end: u64) -> (usize, usize) {
    let all = layout.columns_for(total);
    let end = end.min(total);
    if end <= start {
        return (0, 0);
    }
    let first = start.saturating_sub(layout.fft_size as u64 - 1);
    let c0 = (first / layout.frames_per_column as u64) as usize;
    let c1 = ((end - 1) / layout.frames_per_column as u64) as usize + 1;
    (c0.min(all), c1.min(all))
}

/// Columns [c0, c1) of the spectrogram of a `total`-frame signal, exactly
/// as [`SpectrogramBuilder`] makes them, from `window`: channels holding
/// samples [offset, offset + len), which must cover
/// [c0 · frames_per_column, c1 · frames_per_column + fft_size) within the
/// signal. Returns (c1 - c0) · bins bytes.
pub fn columns(
    layout: &Layout,
    window: &[&[f32]],
    offset: u64,
    total: u64,
    c0: usize,
    c1: usize,
) -> Vec<u8> {
    let bins = layout.bins();
    let c1 = c1.min(layout.columns_for(total));
    let c0 = c0.min(c1);
    let mut cols = Columns::new(*layout, window.len().max(1));
    let src = Source {
        window,
        offset: offset as usize,
        total: total as usize,
    };
    let fpc = layout.frames_per_column as u64;
    let hop = layout.hop as u64;
    // Bytes from column c0 on: the engine writes at column · bins, so it
    // writes into a buffer shifted by c0 columns.
    let mut data = Vec::new();
    let mut s = c0 as u64 * fpc;
    let stop = (c1 as u64 * fpc).min(total);
    while s < stop {
        cols.frame(
            s - c0 as u64 * fpc,
            |c, dst| src.read(c.min(window.len() - 1), s as i64, dst),
            &mut data,
        );
        s += hop;
    }
    if cols.acc_frames > 0 {
        cols.close(&mut data);
    }
    data.resize((c1 - c0) * bins, 0);
    data
}

/// The spectrogram of whole channels.
pub fn spectrogram(input: &[&[f32]], layout: Layout) -> Spectrogram {
    let mut b = SpectrogramBuilder::new(input.len(), layout);
    b.push(input);
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes() {
        assert_eq!(db_cell(0.0), 255);
        assert_eq!(db_cell(10.0), 255);
        assert_eq!(db_cell(-140.0), 0);
        assert_eq!(db_cell(f64::NEG_INFINITY), 0);
        assert_eq!(db_cell(f64::NAN), 0);
        for v in 0..=255u8 {
            assert_eq!(db_cell(cell_db(v)), v);
        }
    }

    #[test]
    fn bytes_from_power() {
        let mut thr = [f64::NEG_INFINITY; 256];
        for (v, t) in thr.iter_mut().enumerate().skip(1) {
            *t = 10f64.powf((DB_FLOOR + (v as f64 - 0.5) * DB_STEP) / 10.0);
        }
        let mut p = 1e-16f64;
        while p < 10.0 {
            let want = db_cell(10.0 * p.log10());
            assert_eq!(byte_of(p, &thr), want, "p = {p:e}");
            p *= 1.003;
        }
        // Right at every threshold.
        for t in &thr[1..] {
            for q in [t * (1.0 - 1e-15), *t, t * (1.0 + 1e-15)] {
                let slow = thr.iter().skip(1).filter(|&&t| q >= t).count() as u8;
                assert_eq!(byte_of(q, &thr), slow);
            }
        }
        assert_eq!(byte_of(0.0, &thr), 0);
        assert_eq!(byte_of(f64::NAN, &thr), 0);
        assert_eq!(byte_of(1e300, &thr), 255);
    }

    #[test]
    fn layouts() {
        // Three minutes at 44.1 kHz fit in 16384 columns of 512-frame hops.
        let l = Layout::new(44100.0, 44100 * 180, None, None, None);
        assert_eq!((l.fft_size, l.hop, l.frames_per_column), (2048, 512, 512));
        // An hour: 19 hops a column would be ≥ 16, so the hop doubles.
        let l = Layout::new(44100.0, 44100 * 3600, None, None, None);
        assert_eq!((l.hop, l.frames_per_column), (1024, 10240));
        let l = Layout::new(48000.0, 48000, Some(1024), Some(128), Some(100));
        assert_eq!((l.fft_size, l.hop, l.frames_per_column), (1024, 128, 512));
    }
}
