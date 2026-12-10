# hash

Streaming MD5, SHA-1, SHA-224, SHA-256, SHA-384, SHA-512 and CRC-32,
written from scratch in Rust for WebAssembly: the engine of LimeKit's Hash
Generator ("verify a download"). `no_std`, no dependencies, no `unsafe`.

```rust
use hash::{Algorithm, Hasher, Hashers};

let mut h = Hasher::new(Algorithm::Sha256);
h.update(b"abc");
assert_eq!(h.finish().to_hex(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");

// Several algorithms, one pass over the data.
let mut all = Hashers::new(&[Algorithm::Md5, Algorithm::Sha1, Algorithm::Sha256]);
all.update(b"abc");
for (algorithm, digest) in all.finish() {
    println!("{} {}", algorithm.name(), digest.to_hex());
}
```

The browser module and its JavaScript API are in `wasm/hash`.

## How it is fast

The compression functions are written for what a WebAssembly engine turns
into machine code: plain 32- and 64-bit integer operations with native
rotates, the state held in locals across every block of an update.

- **Unrolled rounds, renamed variables.** MD5's 64 steps, SHA-1's 80
  rounds, and SHA-2's rounds sixteen at a time are unrolled by macros that
  rotate the variable names instead of moving values, so no round copies
  the state.
- **Short dependency chains.** In every round, the terms that do not
  depend on the previous round's result (`a + T[i] + X[k]` in MD5,
  `h + K[t] + W[t]` in SHA-2) are added first. MD5's G function is written
  `(b & d) + (c & !d)`: the halves share no bit, so `+` stands for `|`
  and `c & !d` leaves the critical path (as in Marc Bevand's and the
  Linux kernel's MD5). SHA-1's Maj is `(b & c) + (d & (b ^ c))` for the
  same reason, and SHA-2's Maj is `b ^ ((a ^ b) & (b ^ c))`, whose `a ^ b`
  is the next round's `b ^ c` (one of the tricks of Intel's fast SHA-256
  paper).
- **Schedules in a 16-word ring**, extended sixteen words at a time in
  place for SHA-2 and one word per round for SHA-1.
- **Whole runs of blocks per call.** Input is compressed straight from the
  caller's slice; only a partial block is ever copied.
- **One pass for several algorithms.** `Hashers` takes the input 16 KB
  at a time and runs every algorithm over that tile while it is in the
  first-level cache.
- **CRC-32 by slicing-by-16** (sixteen table lookups per sixteen bytes,
  independent of each other), with the 16 KB of tables built when a
  CRC-32 hasher is made rather than stored in the module.

Measured and left out: a WebAssembly SIMD message schedule for SHA-256
(+13% for SHA-256, nothing elsewhere; it would make the module need SIMD
for a gain browsers' own SHA-256 dwarfs), SIMD from the autovectoriser
(it finds nothing: each round is one chain), and `opt-level` 3 (within 2%
of `"s"` for 19% more bytes).

## Speed

64 MB in 1 MiB updates, MB/s (2^20 bytes), best of five, on a desktop
x86-64 machine. "TS" is the TypeScript streaming hashers LimeKit used
before (`hashing.ts`), "Web Crypto" is `crypto.subtle.digest` (one-shot,
the whole input at once; no MD5, no streaming), "native" is node:crypto
(OpenSSL with SHA-NI): an upper bound no page can reach.

| | module, node 26 | TS, node 26 | Web Crypto, node 26 | module, Firefox 162 | TS, Firefox 162 | Web Crypto, Firefox 162 | native |
|---|--:|--:|--:|--:|--:|--:|--:|
| MD5 | 846 | 338 | | 842 | 100 | | 1110 |
| SHA-1 | 758 | 258 | 1414 | 727 | 83 | 736 | 2567 |
| SHA-256 | 358 | 204 | 1281 | 358 | 71 | 1422 | 2453 |
| SHA-384 | 537 | 98 | 784 | 516 | 55 | 582 | 1085 |
| SHA-512 | 540 | 96 | 781 | 516 | 55 | 566 | 1085 |
| CRC-32 | 2671 | | | 2560 | | | |
| MD5 + SHA-1 + SHA-256 + SHA-384 + SHA-512, one pass | 111 | 29 | | 106 | 13 | | |

The goals were MD5 500, SHA-1 400, SHA-256 270, SHA-512 400 MB/s (a
throwaway spike reached 528 / - / 278 / 417). Natively the crate does
MD5 879, SHA-1 1040, SHA-256 407, SHA-512 680, CRC-32 3294 MB/s
(`cargo run --release -p limetools-hash --example speed`).

Where a browser has the whole input in memory and wants one SHA digest,
its Web Crypto is as fast or faster (hardware SHA instructions); the
module is for MD5 and CRC-32, for streams (files of any size without
reading them into memory), and for several algorithms in one pass.

## Testing

- `tests/vectors.rs`: RFC 1321's MD5 test suite; the FIPS 180 examples
  NIST publishes for SHA-1, SHA-224, SHA-256, SHA-384 and SHA-512 (empty,
  `abc`, the 448- and 896-bit messages); the CRC-32 check value; one
  million `a`s for every algorithm, whole, in odd pieces and one byte at a
  time; every length from 0 to 400 (all block and padding boundaries of
  every algorithm) whole, byte by byte and in random pieces through
  `Hasher` and `Hashers`; tiles of `Hashers` against single hashers.
- `src/tests.rs`: the length field past 2^29 and 2^32 bytes, near 2^61
  and past 2^63 (SHA-512's 128-bit field, MD5's wrap), with the padded
  tail built independently by hand.
- `wasm/hash/smoke.mjs` (CI, through the WebAssembly build): every
  algorithm against node:crypto and zlib over random data at every length
  0 to 600 one-shot and in random pieces, all seven in one pass, random
  lengths up to 300 KB, NIST SHAVS-style Monte Carlo chains (20 x 1000
  steps) against node, inputs of several 4 MiB slices, the zero-copy path,
  interleaved hashers, and the API's errors.

## Credits

Written from scratch from the specifications: RFC 1321 (MD5), FIPS 180-4
(SHA-1, SHA-2), and the CRC-32 of IEEE 802.3 / ISO 3309 / ITU-T V.42 as
zlib and PNG use it. These were studied for their approaches; no code was
taken from them:

- OpenSSL's CRYPTOGAMS assembly (Andy Polyakov) and Marc Bevand's MD5:
  round scheduling and the additive G/Maj forms.
- The Linux kernel's `lib/crypto` MD5, SHA-1 and SHA-256: unrolled C rounds
  with renamed variables.
- Intel's "Fast SHA-256 Implementations on Intel Architecture Processors"
  (Guilford, Gulley, Gopal, Feghali, Wolrich, Yap, 2012) and "Improving the
  Performance of the Secure Hash Algorithm (SHA-1)" (Locktyukhin, 2010):
  the Maj reuse, adding W+K early, and the SIMD schedules we measured.
- RustCrypto's `md-5`, `sha1` and `sha2` (portable back ends) and
  `crc32fast`.
- "A Systematic Approach to Building High Performance Software-Based CRC
  Generators" (Kounavis and Berry, Intel, 2005) and zlib's CRC-32:
  slicing tables.
- LimeKit's own `hashing.ts`, which this replaces.
