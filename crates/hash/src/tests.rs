//! Unit tests that need the crate's insides: the length field past 2^32
//! and 2^61 bytes. Known answers and chunking are in `tests/vectors.rs`;
//! differential tests against node:crypto are in `wasm/hash/smoke.mjs`.

use crate::block::Blocks;
use crate::{Md5, Sha1, Sha256, Sha512, md5, sha1, sha256, sha512};
use std::vec::Vec;

/// The padded tail of a message of `prefix + tail.len()` bytes whose first
/// `prefix` bytes (a whole number of blocks) were never really hashed:
/// built by hand, independently of `Blocks::finish`.
fn padded_tail(
    prefix: u64,
    tail: &[u8],
    block: usize,
    len_field: usize,
    big_endian: bool,
) -> Vec<u8> {
    let mut m = tail.to_vec();
    m.push(0x80);
    while m.len() % block != block - len_field {
        m.push(0);
    }
    let bits = (prefix as u128 + tail.len() as u128) * 8;
    let field: Vec<u8> = (0..len_field)
        .map(|i| {
            let shift = if big_endian {
                8 * (len_field - 1 - i)
            } else {
                8 * i
            };
            (bits >> shift) as u8
        })
        .collect();
    m.extend_from_slice(&field);
    m
}

const PREFIXES: [u64; 5] = [
    1 << 32,             // past a 32-bit byte counter
    (1 << 32) + 128,     // and not a power of two
    1 << 29,             // a 32-bit bit counter overflows here
    (1 << 61) - 128,     // the last lengths whose bit count fits 64 bits
    (1u64 << 63) + 1024, // bits past 2^64: SHA-512's 128-bit field, MD5's wrap
];

fn tails() -> impl Iterator<Item = Vec<u8>> {
    [0usize, 1, 55, 56, 63, 64, 111, 112, 127, 200]
        .into_iter()
        .map(|n| (0..n).map(|i| (i * 31 + 7) as u8).collect())
}

fn fake(blocks: &mut Blocks<64>, prefix: u64) {
    blocks.set_len(prefix);
}

#[test]
fn md5_length_field_past_4_gib() {
    for prefix in PREFIXES {
        for tail in tails() {
            let mut h = Md5::new();
            fake(h.blocks_mut(), prefix);
            h.update(&tail);
            let got = h.finish();
            let mut s = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
            md5::compress(&mut s, &padded_tail(prefix, &tail, 64, 8, false));
            let want: Vec<u8> = s.iter().flat_map(|w: &u32| w.to_le_bytes()).collect();
            assert_eq!(got.to_vec(), want, "prefix {prefix} tail {}", tail.len());
        }
    }
}

#[test]
fn sha1_length_field_past_4_gib() {
    for prefix in PREFIXES {
        for tail in tails() {
            let mut h = Sha1::new();
            fake(h.blocks_mut(), prefix);
            h.update(&tail);
            let got = h.finish();
            let mut s = [
                0x6745_2301,
                0xefcd_ab89,
                0x98ba_dcfe,
                0x1032_5476,
                0xc3d2_e1f0,
            ];
            sha1::compress(&mut s, &padded_tail(prefix, &tail, 64, 8, true));
            let want: Vec<u8> = s.iter().flat_map(|w: &u32| w.to_be_bytes()).collect();
            assert_eq!(got.to_vec(), want, "prefix {prefix} tail {}", tail.len());
        }
    }
}

#[test]
fn sha256_length_field_past_4_gib() {
    for prefix in PREFIXES {
        for tail in tails() {
            let mut h = Sha256::new();
            let start = [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ];
            fake(h.blocks_mut(), prefix);
            h.update(&tail);
            let got = h.finish();
            let mut s = start;
            sha256::compress(&mut s, &padded_tail(prefix, &tail, 64, 8, true));
            let want: Vec<u8> = s.iter().flat_map(|w: &u32| w.to_be_bytes()).collect();
            assert_eq!(got.to_vec(), want, "prefix {prefix} tail {}", tail.len());
        }
    }
}

#[test]
fn sha512_length_field_past_4_gib_and_2_pow_64_bits() {
    for prefix in PREFIXES {
        for tail in tails() {
            let mut h = Sha512::new();
            h.blocks_mut().set_len(prefix);
            h.update(&tail);
            let got = h.finish();
            let mut s = [
                0x6a09_e667_f3bc_c908,
                0xbb67_ae85_84ca_a73b,
                0x3c6e_f372_fe94_f82b,
                0xa54f_f53a_5f1d_36f1,
                0x510e_527f_ade6_82d1,
                0x9b05_688c_2b3e_6c1f,
                0x1f83_d9ab_fb41_bd6b,
                0x5be0_cd19_137e_2179,
            ];
            sha512::compress(&mut s, &padded_tail(prefix, &tail, 128, 16, true));
            let want: Vec<u8> = s.iter().flat_map(|w: &u64| w.to_be_bytes()).collect();
            assert_eq!(got.to_vec(), want, "prefix {prefix} tail {}", tail.len());
        }
    }
}

#[test]
fn length_counts_every_byte() {
    let mut b = Blocks::<64>::new();
    for n in 0..200 {
        b.update(&[0u8; 37][..n % 38], |_| {});
    }
    let want: u64 = (0..200u64).map(|n| n % 38).sum();
    assert_eq!(b.len(), want);
}
