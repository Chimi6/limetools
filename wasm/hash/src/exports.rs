//! The exports (see the crate documentation). Rust never dereferences a
//! raw pointer here: the host reads and writes memory through the
//! addresses these return, and Rust only sees its own `Vec`s.

extern crate alloc;

use alloc::vec::Vec;
use core::cell::RefCell;
use hash::{ALL_OUTPUT_LEN, Hashers};

#[cfg(target_feature = "atomics")]
compile_error!("the hash module's state assumes one thread: build without the atomics feature");

struct State {
    input: Vec<u8>,
    output: [u8; ALL_OUTPUT_LEN],
    /// Live hashers; a handle is an index plus one.
    hashers: Vec<Option<Hashers>>,
}

/// The module's state. A `static` must be `Sync`; this one is only ever
/// touched from the one thread a WebAssembly instance without the atomics
/// feature has (checked above), and every access goes through the
/// `RefCell`, so a reentrant call would trap rather than alias.
struct OneThread(RefCell<State>);
// SAFETY: see above; there is no second thread to share it with.
unsafe impl Sync for OneThread {}

static STATE: OneThread = OneThread(RefCell::new(State {
    input: Vec::new(),
    output: [0; ALL_OUTPUT_LEN],
    hashers: Vec::new(),
}));

const VERSION: &str = env!("CARGO_PKG_VERSION");
const KNOWN: u32 = (1 << hash::Algorithm::ALL.len()) - 1;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[global_allocator]
static ALLOCATOR: crate::heap::Allocator = crate::heap::Allocator::new();

/// The input buffer, grown to at least `len` bytes. Its address can change
/// when it grows (and the host's views of memory go stale when memory
/// grows), so the host asks again before each write.
#[unsafe(no_mangle)]
pub extern "C" fn input(len: usize) -> *mut u8 {
    let s = &mut *STATE.0.borrow_mut();
    if s.input.len() < len {
        s.input.resize(len, 0);
    }
    s.input.as_mut_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn create(bits: u32) -> u32 {
    if bits & KNOWN == 0 {
        return 0;
    }
    let s = &mut *STATE.0.borrow_mut();
    let h = Some(Hashers::from_bits(bits));
    let slot = match s.hashers.iter().position(Option::is_none) {
        Some(i) => {
            s.hashers[i] = h;
            i
        }
        None => {
            s.hashers.push(h);
            s.hashers.len() - 1
        }
    };
    slot as u32 + 1
}

#[unsafe(no_mangle)]
pub extern "C" fn update(handle: u32, len: usize) -> i32 {
    let s = &mut *STATE.0.borrow_mut();
    match (
        slot(&mut s.hashers, handle).and_then(Option::as_mut),
        s.input.get(..len),
    ) {
        (Some(h), Some(data)) => {
            h.update(data);
            0
        }
        _ => -1,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn finish(handle: u32) -> i32 {
    let s = &mut *STATE.0.borrow_mut();
    match slot(&mut s.hashers, handle).and_then(Option::take) {
        Some(h) => h.finish_into(&mut s.output) as i32,
        None => -1,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn discard(handle: u32) {
    let s = &mut *STATE.0.borrow_mut();
    if let Some(h) = slot(&mut s.hashers, handle) {
        *h = None;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn digest(bits: u32, len: usize) -> i32 {
    if bits & KNOWN == 0 {
        return -1;
    }
    let s = &mut *STATE.0.borrow_mut();
    let Some(data) = s.input.get(..len) else {
        return -1;
    };
    let mut h = Hashers::from_bits(bits);
    h.update(data);
    h.finish_into(&mut s.output) as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    STATE.0.borrow().output.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}

fn slot(hashers: &mut [Option<Hashers>], handle: u32) -> Option<&mut Option<Hashers>> {
    let i = (handle as usize).checked_sub(1)?;
    hashers.get_mut(i).filter(|h| h.is_some())
}
