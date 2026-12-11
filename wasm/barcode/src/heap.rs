//! A small allocator for the module: power-of-two size classes from 16
//! bytes, each with a free list threaded through its free blocks, carved
//! from memory past the module's initial pages as `memory.grow` adds it.
//!
//! Only the encoder-only build (no std) uses it. The encoder allocates
//! little and briefly: the input text, a symbol's few buffers (at most a
//! few tens of kilobytes for version 40), the output. Blocks are never split or
//! merged; a freed block waits on its class's list for the next request
//! of that class. That wastes at most half of each block and nothing else,
//! in a few hundred bytes of code where a general-purpose allocator takes
//! several kilobytes.

use core::alloc::{GlobalAlloc, Layout};
use core::arch::wasm32;
use core::cell::UnsafeCell;
use core::ptr;

/// Class `k` holds blocks of `16 << k` bytes: 16 B to 2 GiB.
const CLASSES: usize = 28;
const PAGE: usize = 65536;

struct Heap {
    free: [*mut u8; CLASSES],
    /// The unused end of the last page grown: `next..end`.
    next: usize,
    end: usize,
}

pub struct Allocator(UnsafeCell<Heap>);

// SAFETY: the module has one thread (`encode.rs` refuses to build with
// the atomics feature), so the heap is never used from two at once.
unsafe impl Sync for Allocator {}

impl Allocator {
    pub const fn new() -> Self {
        Allocator(UnsafeCell::new(Heap {
            free: [ptr::null_mut(); CLASSES],
            next: 0,
            end: 0,
        }))
    }
}

/// The size class for a layout, or `None` when it is too large or wants
/// more than 16-byte alignment (nothing in the module does).
fn class(layout: Layout) -> Option<usize> {
    if layout.align() > 16 {
        return None;
    }
    let size = layout.size().max(16);
    let k = (usize::BITS - (size - 1).leading_zeros()) as usize - 4;
    (k < CLASSES).then_some(k)
}

unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(k) = class(layout) else {
            return ptr::null_mut();
        };
        // SAFETY: one thread, and no reference to the heap outlives a call.
        let heap = unsafe { &mut *self.0.get() };
        let head = heap.free[k];
        if !head.is_null() {
            // SAFETY: a block on a free list holds the next block's address
            // in its first word (written by `dealloc`), and every block is
            // at least 16 bytes and 16-byte aligned.
            heap.free[k] = unsafe { *head.cast::<*mut u8>() };
            return head;
        }
        let size = 16usize << k;
        if heap.end - heap.next < size {
            if heap.end == 0 {
                // First use: start at the end of the initial memory, past
                // the stack and static data.
                heap.next = wasm32::memory_size(0) * PAGE;
                heap.end = heap.next;
            }
            let pages = (size - (heap.end - heap.next)).div_ceil(PAGE);
            if wasm32::memory_grow(0, pages) == usize::MAX {
                return ptr::null_mut();
            }
            heap.end += pages * PAGE;
        }
        // Every block size is a power of two of at least 16 and the region
        // starts on a page, so blocks stay 16-byte aligned.
        let block = heap.next;
        heap.next += size;
        block as *mut u8
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        let Some(k) = class(layout) else {
            return;
        };
        // SAFETY: as in `alloc`; `block` came from `alloc` with this layout,
        // so it is a whole free block of class `k` the caller gave up.
        unsafe {
            let heap = &mut *self.0.get();
            *block.cast::<*mut u8>() = heap.free[k];
            heap.free[k] = block;
        }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller guarantees `new_size`, rounded up to the
        // alignment, does not overflow (GlobalAlloc::realloc's contract).
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        if class(new_layout).is_some() && class(new_layout) == class(layout) {
            return block; // the block already has room
        }
        // SAFETY: as in GlobalAlloc's default `realloc`.
        unsafe {
            let moved = self.alloc(new_layout);
            if !moved.is_null() {
                ptr::copy_nonoverlapping(block, moved, layout.size().min(new_size));
                self.dealloc(block, layout);
            }
            moved
        }
    }
}
