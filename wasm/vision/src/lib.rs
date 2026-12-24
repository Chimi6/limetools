//! The vision module as WebAssembly: C-ABI exports over the module's
//! memory, used by `vision.js`. One thread, 128-bit SIMD.
//!
//! - `buffer(len) -> ptr`: room for a file of `len` bytes, or 0 when there
//!   is none; the next `load` takes it, and the room is given back.
//! - `load(kind) -> code`: 0 press, 1 person, 2 faces near, 3 faces far, 4
//!   face mesh, 5 the finder of text, 6 its reader (after 5). The network of that kind loaded before is gone, whether the new
//!   file is taken or refused.
//! - `pixels(len) -> ptr`: room for RGBA pixels, kept from frame to frame
//!   and only ever made larger; 0 when there is none.
//! - `press_picture(w, h)`, then `press(x, y)`: the mask of the thing at
//!   (x, y), in 0..1.
//! - `person(w, h)`: the mask of the people in the pixels.
//! - `faces(w, h, least) -> how many`: 17 floats each: score, box (middle,
//!   size), six points.
//! - `mesh(w, h, cx, cy, side, turn)`: 5 floats (score, the next square) and
//!   3 for each of 478 points.
//!
//! - `text(w, h) -> how many` pieces of text there are in the pixels;
//!   `text_step(w, h) -> 1` for each read, 0 after the last; then
//!   `text_lines(least)`: 2 floats (how sure, 1 when the page lies on its
//!   side) and 8 for each word (its line, 1 when that stands apart, how sure,
//!   middle x and y, width, height, turn), with the words in UTF-8, a line
//!   feed after each, where a mask would be.
//!
//!   Each gives a code, below 0 for an error; bytes are at `mask_ptr()`,
//!   `mask_len()` and floats at `floats_ptr()`, `floats_len()`, until the
//!   next call.
//! - `message_ptr()`, `message_len()`: what went wrong.
//! - `bytes()`: memory held. `version_ptr()`, `version_len()`.

use std::cell::RefCell;
use vision::{Error, Faces, Mesh, Person, Press, Square, Text};

#[derive(Default)]
struct State {
    file: Vec<u8>,
    pixels: Vec<u8>,
    press: Option<Press>,
    person: Option<Person>,
    faces: Faces,
    mesh: Option<Mesh>,
    finder: Vec<u8>,
    text: Option<Text>,
    mask: Vec<u8>,
    floats: Vec<f32>,
    message: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

const NONE: Error = Error::BadModel("none is loaded");

/// The code for the host, and the message kept.
fn code(message: &mut String, r: Result<i32, Error>) -> i32 {
    match r {
        Ok(v) => v,
        Err(e) => {
            *message = e.to_string();
            match e {
                Error::BadModel(_) => -1,
                Error::BadInput => -2,
                Error::OutOfMemory => -3,
            }
        }
    }
}

fn with(f: impl FnOnce(&mut State) -> Result<i32, Error>) -> i32 {
    STATE.with_borrow_mut(|s| {
        let r = f(s);
        code(&mut s.message, r)
    })
}

/// The first `w * h` pixels of the room for them.
fn frame(pixels: &[u8], w: usize, h: usize) -> Result<&[u8], Error> {
    let n = w.checked_mul(h).and_then(|n| n.checked_mul(4));
    n.and_then(|n| pixels.get(..n)).ok_or(Error::BadInput)
}

#[unsafe(no_mangle)]
pub extern "C" fn buffer(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        s.file = Vec::new();
        if s.file.try_reserve_exact(len).is_err() {
            return core::ptr::null_mut();
        }
        s.file.resize(len, 0);
        s.file.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pixels(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        if len > s.pixels.len() {
            // The old room goes first: a page rarely has space for both.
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
pub extern "C" fn load(kind: u32) -> i32 {
    with(|s| {
        let file = core::mem::take(&mut s.file);
        match kind {
            0 => {
                s.press = None;
                s.press = Some(Press::new(&file)?);
            }
            1 => {
                s.person = None;
                s.person = Some(Person::new(&file)?);
            }
            2 => s.faces.load_near(&file)?,
            3 => s.faces.load_far(&file)?,
            4 => {
                s.mesh = None;
                s.mesh = Some(Mesh::new(&file)?);
            }
            5 => {
                s.text = None;
                s.finder = file;
            }
            6 => {
                s.text = None;
                let finder = core::mem::take(&mut s.finder);
                s.text = Some(Text::new(&finder, &file)?);
            }
            _ => return Err(Error::BadModel("unknown kind")),
        }
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn press_picture(w: usize, h: usize) -> i32 {
    with(|s| {
        let p = s.press.as_mut().ok_or(NONE)?;
        p.picture(frame(&s.pixels, w, h)?, w, h)?;
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn press(x: f32, y: f32) -> i32 {
    with(|s| {
        s.mask = s.press.as_mut().ok_or(NONE)?.at(x, y)?;
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn person(w: usize, h: usize) -> i32 {
    with(|s| {
        let p = s.person.as_mut().ok_or(NONE)?;
        p.run(frame(&s.pixels, w, h)?, w, h, &mut s.mask)?;
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn faces(w: usize, h: usize, least: f32) -> i32 {
    with(|s| {
        let found = s.faces.run(frame(&s.pixels, w, h)?, w, h, least)?;
        s.floats.clear();
        for f in found {
            s.floats.extend([f.score, f.cx, f.cy, f.w, f.h]);
            s.floats.extend(f.points.iter().flat_map(|p| [p.0, p.1]));
        }
        Ok(found.len() as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mesh(w: usize, h: usize, cx: f32, cy: f32, side: f32, turn: f32) -> i32 {
    with(|s| {
        let m = s.mesh.as_mut().ok_or(NONE)?;
        let square = Square { cx, cy, side, turn };
        m.run(frame(&s.pixels, w, h)?, w, h, &square)?;
        let n = m.next;
        s.floats.clear();
        s.floats.extend([m.score, n.cx, n.cy, n.side, n.turn]);
        s.floats.extend(m.points.iter().flatten());
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn text(w: usize, h: usize) -> i32 {
    with(|s| {
        let t = s.text.as_mut().ok_or(NONE)?;
        Ok(t.start(frame(&s.pixels, w, h)?, w, h)? as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn text_step(w: usize, h: usize) -> i32 {
    with(|s| {
        let t = s.text.as_mut().ok_or(NONE)?;
        Ok(t.step(frame(&s.pixels, w, h)?, w, h)? as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn text_lines(least: f32) -> i32 {
    with(|s| {
        let t = s.text.as_ref().ok_or(NONE)?;
        s.floats.clear();
        s.mask.clear();
        s.floats.extend([t.sure(), t.sideways() as u8 as f32]);
        for (i, line) in t.finish(least).iter().enumerate() {
            for w in &line.words {
                let p = w.place;
                let apart = line.apart as u8 as f32;
                s.floats
                    .extend([i as f32, apart, w.sure, p.cx, p.cy, p.w, p.h, p.turn]);
                s.mask.extend_from_slice(w.text.as_bytes());
                s.mask.push(b'\n');
            }
        }
        Ok(0)
    })
}

/// The reader's letters, for the converter's test: UTF-8 at `mask_ptr()`.
#[unsafe(no_mangle)]
pub extern "C" fn text_letters() -> i32 {
    with(|s| {
        s.mask.clear();
        s.mask.extend_from_slice(vision::text::LETTERS.as_bytes());
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mask_len() -> usize {
    STATE.with_borrow(|s| s.mask.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn floats_ptr() -> *const f32 {
    STATE.with_borrow(|s| s.floats.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn floats_len() -> usize {
    STATE.with_borrow(|s| s.floats.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn mask_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.mask.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn message_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.message.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn message_len() -> usize {
    STATE.with_borrow(|s| s.message.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn bytes() -> usize {
    STATE.with_borrow(|s| {
        s.press.as_ref().map_or(0, Press::bytes)
            + s.person.as_ref().map_or(0, Person::bytes)
            + s.faces.bytes()
            + s.mesh.as_ref().map_or(0, Mesh::bytes)
            + s.text.as_ref().map_or(0, Text::bytes)
            + s.pixels.len()
            + s.mask.capacity()
            + 4 * s.floats.capacity()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}
