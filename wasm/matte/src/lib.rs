//! The matte runtime as a WebAssembly module: a few C-ABI exports over the
//! module's memory, used by `matte-worker.js`. Two builds of this crate
//! ship: `matte-threads.wasm` (`wasm32-wasip1-threads`, shared memory, a
//! pool of threads) and `matte.wasm` (`wasm32-unknown-unknown`, one
//! thread). Both use 128-bit SIMD.
//!
//! - `model_buffer(len) -> ptr`: room for a model file; the host writes it
//!   there, then calls `load_model(threads) -> code` (0, or negative with a
//!   message; the buffer is taken over either way).
//! - `pixels(len) -> ptr`: room for RGBA pixels, kept between runs.
//! - `run(width, height, size) -> code`: the alpha mask of the pixels, the
//!   model at `size` x `size` (0: its own size); `mask_ptr()` and
//!   `mask_len()` then give `width * height` bytes. Between layers it calls
//!   the import `env.progress(done, total)` and stops (code -5) when the
//!   word at `cancel_ptr()` is non-zero, which the host may set from
//!   another thread; `run` clears it when it starts.
//! - `message_ptr()`, `message_len()`: the last error.
//! - `arena_bytes()`, `parameters()`, `threads()`: for reports.
//! - `version_ptr()`, `version_len()`.

use matte::{Error, Model, Session};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};

struct State {
    model: Vec<u8>,
    session: Option<Session>,
    pixels: Vec<u8>,
    mask: Vec<u8>,
    raw: Vec<f32>,
    message: String,
}

thread_local! {
    static STATE: RefCell<State> = const {
        RefCell::new(State {
            model: Vec::new(),
            session: None,
            pixels: Vec::new(),
            mask: Vec::new(),
            raw: Vec::new(),
            message: String::new(),
        })
    };
}

static CANCEL: AtomicU32 = AtomicU32::new(0);
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn progress(done: f64, total: f64);
}

#[cfg(not(target_arch = "wasm32"))]
unsafe fn progress(_done: f64, _total: f64) {}

fn code(e: Error) -> i32 {
    match e {
        Error::BadModel(_) => -1,
        Error::BadInput => -2,
        Error::TooSmall => -3,
        Error::OutOfMemory => -4,
        Error::Cancelled => -5,
    }
}

/// Room for a model file of `len` bytes (replacing any earlier model).
#[unsafe(no_mangle)]
pub extern "C" fn model_buffer(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        s.session = None;
        s.model = Vec::new();
        if s.model.try_reserve_exact(len).is_err() {
            return core::ptr::null_mut();
        }
        s.model.resize(len, 0);
        s.model.as_mut_ptr()
    })
}

/// Parses the model written into `model_buffer` and makes a session with
/// `threads` threads.
#[unsafe(no_mangle)]
pub extern "C" fn load_model(threads: usize) -> i32 {
    // The session is made outside the state's borrow: making it starts
    // the pool's threads.
    let bytes = STATE.with_borrow_mut(|s| {
        s.session = None;
        core::mem::take(&mut s.model)
    });
    match Model::parse(bytes) {
        Ok(model) => {
            let session = Session::new(model, threads.clamp(1, 64));
            STATE.with_borrow_mut(|s| s.session = Some(session));
            0
        }
        Err(e) => {
            STATE.with_borrow_mut(|s| s.message = e.to_string());
            code(e)
        }
    }
}

/// The pixel buffer, at least `len` bytes; its address can change as it
/// grows, so the host asks before each image.
#[unsafe(no_mangle)]
pub extern "C" fn pixels(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        if s.pixels.len() < len {
            s.pixels = Vec::new();
            if s.pixels.try_reserve_exact(len).is_err() {
                return core::ptr::null_mut();
            }
            s.pixels.resize(len, 0);
        }
        s.pixels.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn run(width: usize, height: usize, size: usize) -> i32 {
    CANCEL.store(0, Ordering::Relaxed);
    STATE.with_borrow_mut(|s| {
        let State {
            session,
            pixels,
            mask,
            message,
            ..
        } = s;
        let Some(session) = session.as_mut() else {
            *message = "no model loaded".into();
            return -1;
        };
        let Some(len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
            *message = "image too large".into();
            return -2;
        };
        if pixels.len() < len {
            *message = "pixel buffer smaller than the size given".into();
            return -2;
        }
        let mut report = |done: u64, total: u64| {
            // SAFETY: an import with no preconditions.
            unsafe { progress(done as f64, total as f64) };
            CANCEL.load(Ordering::Relaxed) == 0
        };
        *mask = Vec::new();
        match session.mask_rgba(&pixels[..len], width, height, size, &mut report) {
            Ok(m) => {
                *mask = m;
                0
            }
            Err(e) => {
                *message = e.to_string();
                code(e)
            }
        }
    })
}

/// The model's raw output of the last run (`size` x `size` floats, 0..1),
/// copied out for tests; `raw_len()` floats at the pointer returned.
#[unsafe(no_mangle)]
pub extern "C" fn raw_output() -> *const f32 {
    STATE.with_borrow_mut(|s| {
        s.raw = s
            .session
            .as_ref()
            .and_then(|x| x.output())
            .map(|o| o.0)
            .unwrap_or_default();
        s.raw.as_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn raw_len() -> usize {
    STATE.with_borrow(|s| s.raw.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn mask_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.mask.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn mask_len() -> usize {
    STATE.with_borrow(|s| s.mask.len())
}

/// The word that stops a run when set (from any thread).
#[unsafe(no_mangle)]
pub extern "C" fn cancel_ptr() -> *const u32 {
    CANCEL.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn message_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.message.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn message_len() -> usize {
    STATE.with_borrow(|s| s.message.len())
}

/// Working memory of the last run, in bytes.
#[unsafe(no_mangle)]
pub extern "C" fn arena_bytes() -> f64 {
    STATE.with_borrow(|s| s.session.as_ref().map_or(0, |x| x.arena_bytes()) as f64)
}

/// The model's fp16 parameters.
#[unsafe(no_mangle)]
pub extern "C" fn parameters() -> f64 {
    STATE.with_borrow(|s| s.session.as_ref().map_or(0, |x| x.model().parameters()) as f64)
}

/// Threads the session runs on.
#[unsafe(no_mangle)]
pub extern "C" fn threads() -> usize {
    STATE.with_borrow(|s| s.session.as_ref().map_or(0, |x| x.threads()))
}

/// For benchmarks: the loaded session's Winograd tile (0, 2 or 4).
#[unsafe(no_mangle)]
pub extern "C" fn set_winograd(m: usize) {
    STATE.with_borrow_mut(|s| {
        if let Some(x) = s.session.as_mut() {
            x.set_winograd(m);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}
