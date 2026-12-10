//! The hash module as WebAssembly: a few C-ABI exports over the module's
//! linear memory, used by `hash.js`.
//!
//! Algorithms are named by bit (`1 << i`, `i` the index in
//! `hash::Algorithm::ALL`: md5, sha1, sha224, sha256, sha384, sha512,
//! crc32), so one call can name several.
//!
//! - `input(len) -> ptr`: the module's input buffer, at least `len` bytes,
//!   kept from call to call (it only grows). The host writes data there.
//! - `create(bits) -> handle`: a streaming hasher running every algorithm
//!   in `bits` over one pass of the data; 0 when `bits` names none.
//! - `update(handle, len) -> 0 | -1`: hashes the first `len` bytes of the
//!   input buffer; -1 for an unknown handle or a `len` past the buffer.
//! - `finish(handle) -> n | -1`: writes the digests, one after another in
//!   algorithm order, to the output buffer, returns their total length and
//!   frees the handle.
//! - `discard(handle)`: drops a hasher without finishing it.
//! - `digest(bits, len) -> n | -1`: one-shot over the first `len` bytes of
//!   the input buffer, digests to the output buffer like `finish`.
//! - `output_ptr()`: the output buffer (`hash::ALL_OUTPUT_LEN` bytes).
//! - `version_ptr()`, `version_len()`: the module's version.
//!
//! The module is `no_std`: std's panic machinery (message formatting) and
//! its general-purpose allocator would be about half of its size, and it
//! needs neither. A panic (there should be none) traps; memory comes from
//! the small size-class allocator in `heap.rs`. On other targets (clippy,
//! docs) the crate is empty.

#![no_std]

#[cfg(not(target_arch = "wasm32"))]
extern crate std;

#[cfg(target_arch = "wasm32")]
mod exports;
#[cfg(target_arch = "wasm32")]
mod heap;
