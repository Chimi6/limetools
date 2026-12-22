//! The system allocator with a count of the bytes in use, a limit, and a
//! note of the first refusal, so that the host can tell running out of
//! memory from any other trap.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

pub struct Counting;

static USED: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
static REFUSED: AtomicBool = AtomicBool::new(false);

pub fn used() -> usize {
    USED.load(Relaxed)
}

/// Room past the limit. A piece of work that goes over it is refused when it
/// ends ([`over`]), in good order; only one that would go this much further
/// is stopped where it stands.
const SLACK: usize = 64 << 20;

/// Whether more than the limit is in use.
pub fn over() -> bool {
    used() > LIMIT.load(Relaxed)
}

pub fn set_limit(bytes: usize) {
    LIMIT.store(bytes, Relaxed);
}

/// Whether an allocation was refused since the last call.
pub fn refused() -> bool {
    REFUSED.swap(false, Relaxed)
}

fn allowed(more: usize) -> bool {
    let ok = USED
        .load(Relaxed)
        .checked_add(more)
        .is_some_and(|n| n <= LIMIT.load(Relaxed).saturating_add(SLACK));
    if !ok {
        REFUSED.store(true, Relaxed);
    }
    ok
}

fn note(p: *mut u8, more: usize, less: usize) -> *mut u8 {
    if p.is_null() {
        REFUSED.store(true, Relaxed);
    } else {
        USED.fetch_add(more, Relaxed);
        USED.fetch_sub(less, Relaxed);
    }
    p
}

// SAFETY: every call goes to `System` with the same arguments; a refusal is
// the null pointer the trait allows.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if !allowed(l.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller's contract is `System`'s.
        note(unsafe { System.alloc(l) }, l.size(), 0)
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if !allowed(l.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: as above.
        note(unsafe { System.alloc_zeroed(l) }, l.size(), 0)
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        USED.fetch_sub(l.size(), Relaxed);
        // SAFETY: as above.
        unsafe { System.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if n > l.size() && !allowed(n - l.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: as above.
        note(unsafe { System.realloc(p, l, n) }, n, l.size())
    }
}
