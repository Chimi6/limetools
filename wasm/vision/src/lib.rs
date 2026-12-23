//! The vision module as WebAssembly: C-ABI exports over the module's
//! memory, used by `vision.js`. One thread, 128-bit SIMD.
//!
//! - `buffer(len) -> ptr`: room for `len` bytes, or 0 when there is none.
//!   The host writes a model file or RGBA pixels there; the next call to
//!   `load_press` or `picture` takes them, and the room is given back.
//! - `load_press() -> code`: takes the buffer as a press network.
//! - `picture(width, height) -> code`: takes the buffer as the picture.
//! - `press(x, y) -> code`: the mask of the thing at (x, y), in 0..1; then
//!   `mask_ptr()` gives `side() * side()` bytes.
//! - `message_ptr()`, `message_len()`: what went wrong, after a code below 0.
//! - `bytes()`: working memory held. `version_ptr()`, `version_len()`.

use std::cell::RefCell;
use vision::{Error, Press};

#[derive(Default)]
struct State {
    buffer: Vec<u8>,
    press: Option<Press>,
    mask: Vec<u8>,
    message: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

impl State {
    fn code(&mut self, r: Result<(), Error>) -> i32 {
        match r {
            Ok(()) => 0,
            Err(e) => {
                self.message = e.to_string();
                match e {
                    Error::BadModel(_) => -1,
                    Error::BadInput => -2,
                    Error::OutOfMemory => -3,
                }
            }
        }
    }
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(f)
}

#[unsafe(no_mangle)]
pub extern "C" fn buffer(len: usize) -> *mut u8 {
    with(|s| {
        s.buffer = Vec::new();
        if s.buffer.try_reserve_exact(len).is_err() {
            return core::ptr::null_mut();
        }
        s.buffer.resize(len, 0);
        s.buffer.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn load_press() -> i32 {
    with(|s| {
        s.press = None;
        let file = core::mem::take(&mut s.buffer);
        let r = Press::new(&file).map(|p| s.press = Some(p));
        s.code(r)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn picture(width: usize, height: usize) -> i32 {
    with(|s| {
        let pixels = core::mem::take(&mut s.buffer);
        let r = match &mut s.press {
            Some(p) => p.picture(&pixels, width, height),
            None => Err(Error::BadModel("none is loaded")),
        };
        s.code(r)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn press(x: f32, y: f32) -> i32 {
    with(|s| {
        let r = match &mut s.press {
            Some(p) => p.at(x, y).map(|m| s.mask = m),
            None => Err(Error::BadModel("none is loaded")),
        };
        s.code(r)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn side() -> usize {
    vision::press::SIDE
}

#[unsafe(no_mangle)]
pub extern "C" fn mask_ptr() -> *const u8 {
    with(|s| s.mask.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn message_ptr() -> *const u8 {
    with(|s| s.message.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn message_len() -> usize {
    with(|s| s.message.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn bytes() -> usize {
    with(|s| s.press.as_ref().map_or(0, Press::bytes) + s.mask.capacity())
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}
