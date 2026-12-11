//! Silence detection: a level envelope (RMS in short windows, the loudest
//! channel), and the silent spans in it.
//!
//! [`LevelMeter`] streams a signal into one level a window (dBFS RMS of the
//! loudest channel, floored at [`FLOOR_DB`]). [`find_silences`] then finds
//! the runs of windows under a threshold that last at least a minimum
//! length, and gives them back as frame spans, shrunk by a padding on each
//! side that touches sound (so the start of a word or the tail of a note
//! is kept). A run at the very start or end of the signal is not padded on
//! that side: leading and trailing silence go entirely.
//!
//! The envelope is small (100 values a second at 10 ms), so a tool can
//! measure it once and re-run the search as its settings change.

/// The lowest level reported, dBFS (digital silence reads this).
pub const FLOOR_DB: f32 = -150.0;

/// Streams planar audio into one level per `hop` frames.
pub struct LevelMeter {
    hop: usize,
    sums: Vec<f64>,
    count: usize,
    levels: Vec<f32>,
}

impl LevelMeter {
    /// `hop` frames a window (at least 1).
    pub fn new(channels: usize, hop: usize) -> LevelMeter {
        LevelMeter {
            hop: hop.max(1),
            sums: vec![0.0; channels.max(1)],
            count: 0,
            levels: Vec::new(),
        }
    }

    /// Frames a window.
    pub fn hop(&self) -> usize {
        self.hop
    }

    fn close(&mut self) {
        let mut ms = 0.0f64;
        for s in &mut self.sums {
            ms = ms.max(*s / self.count as f64);
            *s = 0.0;
        }
        let db = if ms > 0.0 {
            (10.0 * ms.log10()) as f32
        } else {
            FLOOR_DB
        };
        self.levels.push(db.max(FLOOR_DB));
        self.count = 0;
    }

    /// Adds a chunk (one slice per channel, all the same length).
    pub fn push(&mut self, chunk: &[&[f32]]) {
        let n = chunk.first().map_or(0, |c| c.len());
        let mut i = 0;
        while i < n {
            let take = (self.hop - self.count).min(n - i);
            for (s, c) in self.sums.iter_mut().zip(chunk) {
                let mut acc = 0.0f64;
                for &v in &c[i..i + take] {
                    acc += (v as f64) * (v as f64);
                }
                *s += acc;
            }
            self.count += take;
            i += take;
            if self.count == self.hop {
                self.close();
            }
        }
    }

    /// Ends the stream (a last, shorter window counts too) and returns the levels.
    pub fn finish(mut self) -> Vec<f32> {
        if self.count > 0 {
            self.close();
        }
        self.levels
    }
}

/// The level envelope of whole channels.
pub fn levels(channels: &[&[f32]], hop: usize) -> Vec<f32> {
    let mut m = LevelMeter::new(channels.len(), hop);
    m.push(channels);
    m.finish()
}

/// Silent spans `[start, end)` in frames, from an envelope of `hop`-frame
/// windows over a signal `frames` long: runs of windows quieter than
/// `threshold_db` that last at least `min_frames`, shrunk by `pad_frames`
/// on each side next to sound. Spans are sorted and do not overlap.
pub fn find_silences(
    levels: &[f32],
    hop: usize,
    frames: u64,
    threshold_db: f64,
    min_frames: u64,
    pad_frames: u64,
) -> Vec<(u64, u64)> {
    let hop = hop.max(1) as u64;
    let mut spans = Vec::new();
    let mut run: Option<usize> = None;
    let close = |from: usize, to: usize, spans: &mut Vec<(u64, u64)>| {
        let a = (from as u64 * hop).min(frames);
        let b = (to as u64 * hop).min(frames);
        if b <= a || b - a < min_frames.max(1) {
            return;
        }
        let s = if a == 0 { 0 } else { a + pad_frames };
        let e = if b >= frames {
            frames
        } else {
            b.saturating_sub(pad_frames)
        };
        if e > s {
            spans.push((s, e));
        }
    };
    for (i, &l) in levels.iter().enumerate() {
        let quiet = (l as f64) < threshold_db;
        match (quiet, run) {
            (true, None) => run = Some(i),
            (false, Some(r)) => {
                close(r, i, &mut spans);
                run = None;
            }
            _ => {}
        }
    }
    if let Some(r) = run {
        close(r, levels.len(), &mut spans);
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_of_a_square_and_silence() {
        let mut x = vec![0.5f32; 100];
        x.extend(vec![0.0; 100]);
        let l = levels(&[&x], 50);
        assert_eq!(l.len(), 4);
        assert!((l[0] - (-6.0206)).abs() < 1e-3);
        assert_eq!(l[2], FLOOR_DB);
    }

    #[test]
    fn loudest_channel_counts() {
        let a = vec![0.0f32; 10];
        let b = vec![1.0f32; 10];
        let l = levels(&[&a, &b], 10);
        assert!(l[0].abs() < 1e-6);
    }

    #[test]
    fn partial_last_window() {
        let x = vec![1.0f32; 25];
        assert_eq!(levels(&[&x], 10).len(), 3);
    }

    #[test]
    fn runs_padding_and_edges() {
        // Windows of 10 frames: quiet 0..3, loud 3..5, quiet 5..6 (too short), loud 6..8, quiet 8..12.
        let q = -80.0;
        let l = [q, q, q, 0.0, 0.0, q, 0.0, 0.0, q, q, q, q];
        let s = find_silences(&l, 10, 115, -40.0, 20, 2);
        // Leading run: not padded at the start; trailing run: not padded at the end (clipped to 115).
        assert_eq!(s, vec![(0, 28), (82, 115)]);
    }

    #[test]
    fn padding_can_swallow_a_span() {
        let l = [0.0, -90.0, -90.0, 0.0];
        assert_eq!(find_silences(&l, 10, 40, -40.0, 10, 10), vec![]);
        assert_eq!(find_silences(&l, 10, 40, -40.0, 10, 5), vec![(15, 25)]);
    }
}
