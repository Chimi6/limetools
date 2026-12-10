//! Known answers from the standards (RFC 1321's test suite, the FIPS 180
//! examples NIST publishes, the CRC-32 check value), the million-'a'
//! messages, and the same digest whatever the chunking, at every length
//! across the block and padding boundaries. The differential tests against
//! node:crypto over random inputs are in `wasm/hash/smoke.mjs`.

use hash::{Algorithm, Hasher, Hashers, digest};

const ABC_448: &[u8] = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
const ABC_896: &[u8] = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";

fn hex(a: Algorithm, data: &[u8]) -> String {
    digest(a, data).to_hex()
}

#[test]
fn md5_rfc1321_suite() {
    let cases: [(&[u8], &str); 7] = [
        (b"", "d41d8cd98f00b204e9800998ecf8427e"),
        (b"a", "0cc175b9c0f1b6a831c399e269772661"),
        (b"abc", "900150983cd24fb0d6963f7d28e17f72"),
        (b"message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
        (
            b"abcdefghijklmnopqrstuvwxyz",
            "c3fcd3d76192e4007dfb496cca67e13b",
        ),
        (
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
            "d174ab98d277d9f5a5611c2c9f419d9f",
        ),
        (
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890",
            "57edf4a22be3c955ac49da2e2107b67a",
        ),
    ];
    for (m, want) in cases {
        assert_eq!(
            hex(Algorithm::Md5, m),
            want,
            "{:?}",
            core::str::from_utf8(m)
        );
    }
}

#[test]
fn fips180_examples() {
    use Algorithm::*;
    let cases: [(Algorithm, &[u8], &str); 16] = [
        (Sha1, b"", "da39a3ee5e6b4b0d3255bfef95601890afd80709"),
        (Sha1, b"abc", "a9993e364706816aba3e25717850c26c9cd0d89d"),
        (Sha1, ABC_448, "84983e441c3bd26ebaae4aa1f95129e5e54670f1"),
        (
            Sha224,
            b"",
            "d14a028c2a3a2bc9476102bb288234c415a2b01f828ea62ac5b3e42f",
        ),
        (
            Sha224,
            b"abc",
            "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
        ),
        (
            Sha224,
            ABC_448,
            "75388b16512776cc5dba5da1fd890150b0c6455cb4f58b1952522525",
        ),
        (
            Sha256,
            b"",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            Sha256,
            b"abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            Sha256,
            ABC_448,
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            Sha384,
            b"",
            "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b",
        ),
        (
            Sha384,
            b"abc",
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
        ),
        (
            Sha384,
            ABC_896,
            "09330c33f71147e83d192fc782cd1b4753111b173b3b05d22fa08086e3b0f712fcc7c71a557e2db966c3e9fa91746039",
        ),
        (
            Sha512,
            b"",
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
        ),
        (
            Sha512,
            b"abc",
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
        ),
        (
            Sha512,
            ABC_896,
            "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909",
        ),
        (Crc32, b"123456789", "cbf43926"),
    ];
    for (a, m, want) in cases {
        assert_eq!(
            hex(a, m),
            want,
            "{} of {:?}",
            a.name(),
            core::str::from_utf8(m)
        );
    }
    assert_eq!(hex(Crc32, b""), "00000000");
}

#[test]
fn million_a() {
    use Algorithm::*;
    let cases = [
        (Md5, "7707d6ae4e027c70eea2a935c2296f21"),
        (Sha1, "34aa973cd4c4daa4f61eeb2bdbad27316534016f"),
        (
            Sha224,
            "20794655980c91d8bbb4c1ea97618a4bf03f42581948b2ee4ee7ad67",
        ),
        (
            Sha256,
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
        ),
        (
            Sha384,
            "9d0e1809716474cb086e834e310a4a1ced149e9c00f248527972cec5704c2a5b07b8b3dc38ecc4ebae97ddd87f3d8985",
        ),
        (
            Sha512,
            "e718483d0ce769644e2e42c7bc15b4638e1f98b13b2044285632a803afa973ebde0ff244877ea60a4cb0432ce577c31beb009c5c2c49aa2e4eadb217ad8cc09b",
        ),
        (Crc32, "dc25bfbc"),
    ];
    let a_million = vec![b'a'; 1_000_000];
    // Also as 1,000,000 one-byte updates and as odd pieces.
    let mut all = Hashers::new(&Algorithm::ALL);
    let mut bytewise: Vec<Hasher> = Algorithm::ALL.iter().map(|&a| Hasher::new(a)).collect();
    for piece in a_million.chunks(9973) {
        all.update(piece);
    }
    for _ in 0..1_000_000 {
        for h in &mut bytewise {
            h.update(b"a");
        }
    }
    let all = all.finish();
    for (i, (a, want)) in cases.into_iter().enumerate() {
        assert_eq!(hex(a, &a_million), want, "{}", a.name());
        assert_eq!(all[i].0, a);
        assert_eq!(all[i].1.to_hex(), want, "{} via Hashers", a.name());
        assert_eq!(
            bytewise.remove(0).finish().to_hex(),
            want,
            "{} byte by byte",
            a.name()
        );
    }
}

/// A small deterministic generator (SplitMix64) for test data and splits.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Every length from 0 to 3 blocks of SHA-512 (every padding boundary of
/// every algorithm), each fed whole, a byte at a time, and in random
/// pieces including empty ones, through `Hasher` and through `Hashers`.
#[test]
fn chunking_never_changes_a_digest() {
    let mut rng = Rng(1);
    let data: Vec<u8> = (0..400).map(|_| rng.next() as u8).collect();
    for len in 0..=400 {
        let m = &data[..len];
        let whole: Vec<_> = Algorithm::ALL.iter().map(|&a| digest(a, m)).collect();
        for (k, &a) in Algorithm::ALL.iter().enumerate() {
            let mut h = Hasher::new(a);
            for b in m {
                h.update(core::slice::from_ref(b));
            }
            assert_eq!(h.finish(), whole[k], "{} bytewise len {len}", a.name());
            let mut h = Hasher::new(a);
            let mut i = 0;
            while i < len {
                let n = rng.below(150).min(len - i);
                h.update(&m[i..i + n]);
                i += n;
            }
            assert_eq!(h.finish(), whole[k], "{} random pieces len {len}", a.name());
        }
        let mut all = Hashers::new(&Algorithm::ALL);
        let mut i = 0;
        while i < len {
            let n = rng.below(300).min(len - i);
            all.update(&m[i..i + n]);
            i += n;
        }
        let got: Vec<_> = all.finish().into_iter().map(|(_, d)| d).collect();
        assert_eq!(got, whole, "Hashers len {len}");
    }
}

/// Big inputs that cross `TILE` boundaries in `Hashers`, against single
/// hashers fed the whole input.
#[test]
fn hashers_tiles_match_single_hashers() {
    let mut rng = Rng(7);
    let data: Vec<u8> = (0..(3 * hash::TILE + 4321))
        .map(|_| rng.next() as u8)
        .collect();
    for bits in [0b111_1111u32, 0b000_1001, 0b110_0000, 0b100_0000] {
        let mut all = Hashers::from_bits(bits);
        let mut i = 0;
        while i < data.len() {
            let n = rng.below(2 * hash::TILE).min(data.len() - i);
            all.update(&data[i..i + n]);
            i += n;
        }
        for (a, d) in all.finish() {
            assert!(bits & a.bit() != 0);
            assert_eq!(d, digest(a, &data), "{}", a.name());
        }
    }
    assert!(Hashers::from_bits(0).is_empty());
    assert_eq!(
        Hashers::new(&[Algorithm::Sha1, Algorithm::Sha1])
            .algorithms()
            .count(),
        1
    );
}

#[test]
fn finish_into_concatenates_in_order() {
    let mut all = Hashers::from_bits(u32::MAX);
    all.update(b"abc");
    let mut out = [0u8; hash::ALL_OUTPUT_LEN];
    assert_eq!(all.finish_into(&mut out), hash::ALL_OUTPUT_LEN);
    let mut at = 0;
    for a in Algorithm::ALL {
        let d = digest(a, b"abc");
        assert_eq!(&out[at..at + a.output_len()], d.as_bytes(), "{}", a.name());
        at += a.output_len();
    }
}
