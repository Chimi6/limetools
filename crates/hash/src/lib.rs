//! Streaming MD5, SHA-1, SHA-224, SHA-256, SHA-384, SHA-512 and CRC-32,
//! written from scratch for WebAssembly.
//!
//! ```
//! use hash::{Algorithm, Hasher, Hashers};
//!
//! // One algorithm, fed in pieces.
//! let mut h = Hasher::new(Algorithm::Sha256);
//! h.update(b"a");
//! h.update(b"bc");
//! assert_eq!(
//!     h.finish().to_hex(),
//!     "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
//! );
//!
//! // Several algorithms over one pass of the data.
//! let mut all = Hashers::new(&[Algorithm::Md5, Algorithm::Sha1]);
//! all.update(b"abc");
//! let digests = all.finish();
//! assert_eq!(digests[0].1.to_hex(), "900150983cd24fb0d6963f7d28e17f72");
//! assert_eq!(digests[1].1.to_hex(), "a9993e364706816aba3e25717850c26c9cd0d89d");
//!
//! // One-shot.
//! assert_eq!(hash::digest(Algorithm::Crc32, b"123456789").to_hex(), "cbf43926");
//! ```
//!
//! Each algorithm is in its own source module with the details of how it
//! is made fast. The crate is `no_std` (CRC-32 needs `alloc` for its
//! tables), has no dependencies and no `unsafe`.
//!
//! MD5 and SHA-1 are broken for security (collisions can be made at will);
//! they are here because downloads still publish them as checksums.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod block;
mod crc32;
mod md5;
mod sha1;
mod sha256;
mod sha512;

pub use crc32::Crc32;
pub use md5::Md5;
pub use sha1::Sha1;
pub use sha256::Sha256;
pub use sha512::Sha512;

/// A hash function. The discriminants are the bit positions of
/// [`Algorithm::bit`], which the WebAssembly module uses to name a set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Algorithm {
    Md5 = 0,
    Sha1 = 1,
    Sha224 = 2,
    Sha256 = 3,
    Sha384 = 4,
    Sha512 = 5,
    Crc32 = 6,
}

impl Algorithm {
    pub const ALL: [Algorithm; 7] = [
        Algorithm::Md5,
        Algorithm::Sha1,
        Algorithm::Sha224,
        Algorithm::Sha256,
        Algorithm::Sha384,
        Algorithm::Sha512,
        Algorithm::Crc32,
    ];

    /// The lower-case name: `md5`, `sha1`, `sha224`, `sha256`, `sha384`,
    /// `sha512`, `crc32`.
    pub const fn name(self) -> &'static str {
        match self {
            Algorithm::Md5 => "md5",
            Algorithm::Sha1 => "sha1",
            Algorithm::Sha224 => "sha224",
            Algorithm::Sha256 => "sha256",
            Algorithm::Sha384 => "sha384",
            Algorithm::Sha512 => "sha512",
            Algorithm::Crc32 => "crc32",
        }
    }

    /// The digest length in bytes.
    pub const fn output_len(self) -> usize {
        match self {
            Algorithm::Md5 => 16,
            Algorithm::Sha1 => 20,
            Algorithm::Sha224 => 28,
            Algorithm::Sha256 => 32,
            Algorithm::Sha384 => 48,
            Algorithm::Sha512 => 64,
            Algorithm::Crc32 => 4,
        }
    }

    pub const fn bit(self) -> u32 {
        1 << self as u32
    }

    pub fn from_index(i: u32) -> Option<Algorithm> {
        Self::ALL.get(i as usize).copied()
    }
}

/// A finished digest: up to 64 bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Digest {
    bytes: [u8; 64],
    len: u8,
}

impl Digest {
    fn new(src: &[u8]) -> Self {
        let mut bytes = [0u8; 64];
        bytes[..src.len()].copy_from_slice(src);
        Digest {
            bytes,
            len: src.len() as u8,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }

    /// Lower-case hexadecimal.
    pub fn to_hex(&self) -> alloc::string::String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut s = alloc::string::String::with_capacity(self.len as usize * 2);
        for &b in self.as_bytes() {
            s.push(HEX[(b >> 4) as usize] as char);
            s.push(HEX[(b & 15) as usize] as char);
        }
        s
    }
}

impl core::fmt::Debug for Digest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// One streaming hash of any [`Algorithm`].
#[derive(Clone)]
pub enum Hasher {
    Md5(Md5),
    Sha1(Sha1),
    Sha224(Sha256),
    Sha256(Sha256),
    Sha384(Sha512),
    Sha512(Sha512),
    Crc32(Crc32),
}

impl Hasher {
    pub fn new(algorithm: Algorithm) -> Self {
        match algorithm {
            Algorithm::Md5 => Hasher::Md5(Md5::new()),
            Algorithm::Sha1 => Hasher::Sha1(Sha1::new()),
            Algorithm::Sha224 => Hasher::Sha224(Sha256::new_224()),
            Algorithm::Sha256 => Hasher::Sha256(Sha256::new()),
            Algorithm::Sha384 => Hasher::Sha384(Sha512::new_384()),
            Algorithm::Sha512 => Hasher::Sha512(Sha512::new()),
            Algorithm::Crc32 => Hasher::Crc32(Crc32::new()),
        }
    }

    pub fn algorithm(&self) -> Algorithm {
        match self {
            Hasher::Md5(_) => Algorithm::Md5,
            Hasher::Sha1(_) => Algorithm::Sha1,
            Hasher::Sha224(_) => Algorithm::Sha224,
            Hasher::Sha256(_) => Algorithm::Sha256,
            Hasher::Sha384(_) => Algorithm::Sha384,
            Hasher::Sha512(_) => Algorithm::Sha512,
            Hasher::Crc32(_) => Algorithm::Crc32,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Md5(h) => h.update(data),
            Hasher::Sha1(h) => h.update(data),
            Hasher::Sha224(h) | Hasher::Sha256(h) => h.update(data),
            Hasher::Sha384(h) | Hasher::Sha512(h) => h.update(data),
            Hasher::Crc32(h) => h.update(data),
        }
    }

    pub fn finish(self) -> Digest {
        match self {
            Hasher::Md5(h) => Digest::new(&h.finish()),
            Hasher::Sha1(h) => Digest::new(&h.finish()),
            Hasher::Sha224(h) => Digest::new(&h.finish_224()),
            Hasher::Sha256(h) => Digest::new(&h.finish()),
            Hasher::Sha384(h) => Digest::new(&h.finish_384()),
            Hasher::Sha512(h) => Digest::new(&h.finish()),
            Hasher::Crc32(h) => Digest::new(&h.finish()),
        }
    }
}

/// How much of the input each algorithm takes before the next one gets
/// the same bytes, when several hash one stream: small enough that the
/// tile is still in the first-level cache for the second algorithm on,
/// large enough that switching costs nothing.
pub const TILE: usize = 16 * 1024;

/// Several algorithms over one pass of the data, each a [`Hasher`]. The
/// input is taken a [`TILE`] at a time, every algorithm hashing that tile
/// while it is still in cache, so memory is read once whatever the number
/// of algorithms.
#[derive(Clone)]
pub struct Hashers {
    hashers: [Option<Hasher>; 7],
}

impl Hashers {
    /// The algorithms to run; repeats are ignored.
    pub fn new(algorithms: &[Algorithm]) -> Self {
        let mut hashers: [Option<Hasher>; 7] = Default::default();
        for &a in algorithms {
            hashers[a as usize].get_or_insert_with(|| Hasher::new(a));
        }
        Hashers { hashers }
    }

    /// From a bit set of [`Algorithm::bit`]s; bits past the last algorithm
    /// are ignored.
    pub fn from_bits(bits: u32) -> Self {
        let mut hashers: [Option<Hasher>; 7] = Default::default();
        for a in Algorithm::ALL {
            if bits & a.bit() != 0 {
                hashers[a as usize] = Some(Hasher::new(a));
            }
        }
        Hashers { hashers }
    }

    /// The algorithms, in [`Algorithm::ALL`] order.
    pub fn algorithms(&self) -> impl Iterator<Item = Algorithm> + '_ {
        self.hashers.iter().flatten().map(Hasher::algorithm)
    }

    pub fn is_empty(&self) -> bool {
        self.hashers.iter().all(Option::is_none)
    }

    pub fn update(&mut self, data: &[u8]) {
        let mut live = self.hashers.iter_mut().flatten();
        if let (Some(only), None) = (live.next(), live.next()) {
            only.update(data);
            return;
        }
        for tile in data.chunks(TILE) {
            for h in self.hashers.iter_mut().flatten() {
                h.update(tile);
            }
        }
    }

    /// The digests, in [`Algorithm::ALL`] order.
    pub fn finish(self) -> alloc::vec::Vec<(Algorithm, Digest)> {
        self.hashers
            .into_iter()
            .flatten()
            .map(|h| (h.algorithm(), h.finish()))
            .collect()
    }

    /// The digests written one after another into `out` (in
    /// [`Algorithm::ALL`] order); returns the bytes written. `out` must hold
    /// at least 212 bytes, the sum of every digest length.
    pub fn finish_into(self, out: &mut [u8]) -> usize {
        let mut n = 0;
        for h in self.hashers.into_iter().flatten() {
            let d = h.finish();
            let b = d.as_bytes();
            out[n..n + b.len()].copy_from_slice(b);
            n += b.len();
        }
        n
    }
}

/// Every digest length together: the most [`Hashers::finish_into`] writes.
pub const ALL_OUTPUT_LEN: usize = 16 + 20 + 28 + 32 + 48 + 64 + 4;

/// One-shot: the digest of `data`.
pub fn digest(algorithm: Algorithm, data: &[u8]) -> Digest {
    let mut h = Hasher::new(algorithm);
    h.update(data);
    h.finish()
}

#[cfg(test)]
mod tests;
