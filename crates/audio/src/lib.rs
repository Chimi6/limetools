//! Audio DSP for the browser, written from scratch.
//!
//! - [`stretch`]: pitch-preserving time-stretch (0.25× to 4×) and pitch
//!   shift, by WSOLA ([`wsola`], the default) or a phase vocoder
//!   ([`vocoder`]), phase-coherent across channels, streaming.
//! - [`resample`](mod@resample): polyphase windowed-sinc sample-rate conversion.
//! - [`loudness`]: ITU-R BS.1770-4 / EBU R128 loudness (momentary,
//!   short-term, integrated, loudness range) and true peak.
//! - [`dynamics`]: gain, fades, and a look-ahead true-peak limiter, which
//!   with the meter makes loudness normalisation.
//! - [`peaks`]: min/max waveform peaks, streaming, as a mipmap pyramid.
//! - [`silence`]: a level envelope and the silent spans in it.
//! - [`denoise`](mod@denoise): noise reduction by a spectral gate learnt from a noise
//!   profile.
//! - [`spectral`]: spectral edits, boxes of time × frequency removed,
//!   turned down or boosted by an STFT mask, whole or a span at a time.
//! - [`spectrogram`](mod@spectrogram): a streaming spectrogram, one byte a
//!   cell, and any span of its columns recomputed.
//!
//! Audio is planar `f32` (one slice per channel). Every processor streams:
//! `push` chunks of any size, then `finish`; output goes to one `Vec<f32>`
//! per channel, and a whole-signal function wraps each for convenience.
//!
//! ```
//! use audio::{stretch, Method};
//! let rate = 44100.0;
//! let tone: Vec<f32> = (0..44100).map(|i| (i as f32 * 0.0627).sin() * 0.5).collect();
//! let out = stretch::stretch(&[&tone], rate, 1.5, 1.0, Method::Vocoder);
//! assert_eq!(out[0].len(), 29400);
//! ```
//!
//! No dependencies; `std` only for float maths.

#![forbid(unsafe_code)]

pub mod denoise;
pub mod dynamics;
pub mod fastmath;
pub mod fft;
pub mod loudness;
pub mod peaks;
pub mod resample;
pub mod silence;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod simd;
pub mod spectral;
pub mod spectrogram;
pub mod stretch;
pub mod vocoder;
pub mod window;
pub mod wsola;

pub use denoise::{Denoiser, denoise};
pub use dynamics::{FadeShape, Limiter, apply_fades, apply_gain, db_to_gain};
pub use loudness::{Loudness, Meter, measure};
pub use peaks::{Peaks, peaks_fixed};
pub use resample::{Quality, Resampler, resample};
pub use silence::{LevelMeter, find_silences, levels};
pub use spectral::{SpectralEdit, spectral_mask, spectral_mask_range, spectral_span};
pub use spectrogram::{Layout, Spectrogram, SpectrogramBuilder};
pub use stretch::{Method, Stretcher};

/// Limits on what callers may ask for (hostile-input bounds).
pub mod limits {
    /// Channels per stream.
    pub const MAX_CHANNELS: usize = 32;
    /// Sample rates, Hz.
    pub const MIN_RATE: f64 = 1000.0;
    pub const MAX_RATE: f64 = 768_000.0;
    /// Speed and pitch ratios.
    pub const MIN_SPEED: f64 = 0.25;
    pub const MAX_SPEED: f64 = 4.0;
    pub const MIN_PITCH: f64 = 0.25;
    pub const MAX_PITCH: f64 = 4.0;
    /// The stretch the core does (speed / pitch).
    pub const MIN_CORE_SPEED: f64 = 0.125;
    pub const MAX_CORE_SPEED: f64 = 4.0;
}

/// Gain (dB) that brings `measured` integrated loudness to `target` LUFS;
/// 0 for silence.
pub fn normalisation_gain(measured: f64, target: f64) -> f64 {
    if measured.is_finite() {
        target - measured
    } else {
        0.0
    }
}
