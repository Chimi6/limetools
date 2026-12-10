//! The barcode module as WebAssembly: C-ABI exports over the module's
//! linear memory, used by `barcode.js`. Two builds come from this crate:
//!
//! - `barcode.wasm` (feature `decode`, the default): the decoder
//!   (`decode.rs`).
//! - `barcode-encode.wasm` (feature `encode` alone): the encoder
//!   (`encode.rs`), for pages that only write codes. Without the decoder
//!   the crate is `no_std`, with a trapping panic handler and the small
//!   size-class allocator in `heap.rs`: std's panic formatting and its
//!   allocator would be most of an encoder-only module.
//!
//! Both features together give one module that does both.
//!
//! Every build exports `version_ptr()` and `version_len()`, the module's
//! version.

#![cfg_attr(not(feature = "decode"), no_std)]

#[cfg(all(not(feature = "decode"), not(target_arch = "wasm32")))]
extern crate std;

#[cfg(feature = "decode")]
mod decode;
#[cfg(feature = "decode")]
pub use decode::write_json;

#[cfg(any(feature = "encode-qr", feature = "encode-linear"))]
mod encode;

#[cfg(all(not(feature = "decode"), target_arch = "wasm32"))]
mod heap;

#[cfg(all(not(feature = "decode"), target_arch = "wasm32"))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[cfg(all(not(feature = "decode"), target_arch = "wasm32"))]
#[global_allocator]
static ALLOCATOR: heap::Allocator = heap::Allocator::new();

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}
