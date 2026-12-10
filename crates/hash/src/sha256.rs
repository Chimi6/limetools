//! SHA-256 and SHA-224 (FIPS 180-4).
//!
//! Sixteen rounds are unrolled at a time, the variables renamed rather than
//! moved. Before each group of sixteen after the first, the next sixteen
//! schedule words are computed in place in a 16-word ring (in order, each
//! new word only reads words already new or still old exactly as the
//! recurrence asks). `h + K[t] + W[t]` does not depend on the round before,
//! so it is added first; Ch is `g ^ (e & (f ^ g))` and Maj is
//! `b ^ ((a ^ b) & (b ^ c))`, whose `a ^ b` is the next round's `b ^ c`.
//!
//! A WebAssembly SIMD schedule (four words a step, the sigma-1 term in two
//! halves, the constants added as vectors) was measured at +13% for
//! SHA-256 in node and Firefox and nothing for the rest; not enough to
//! make the module need SIMD, since browsers' own SHA-256 (Web Crypto) is
//! three times faster again for one-shot input. The autovectoriser finds
//! nothing to do in any of these functions (their rounds are one chain).

use crate::block::Blocks;

#[rustfmt::skip]
const K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
    0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
    0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
    0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
    0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
    0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
    0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
];

#[rustfmt::skip]
const IV_256: [u32; 8] = [
    0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
];
#[rustfmt::skip]
const IV_224: [u32; 8] = [
    0xc105_9ed8, 0x367c_d507, 0x3070_dd17, 0xf70e_5939, 0xffc0_0b31, 0x6858_1511, 0x64f9_8fa7, 0xbefa_4fa4,
];

/// SHA-256, or SHA-224 (another start value, the output cut to 28 bytes).
#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    blocks: Blocks<64>,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub const fn new() -> Self {
        Self {
            state: IV_256,
            blocks: Blocks::new(),
        }
    }

    /// A SHA-224 hasher; `finish` returns 32 bytes, of which the first 28
    /// are the digest (`finish_224` cuts them).
    pub const fn new_224() -> Self {
        Self {
            state: IV_224,
            blocks: Blocks::new(),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        let state = &mut self.state;
        self.blocks.update(data, |b| compress(state, b));
    }

    pub fn finish(mut self) -> [u8; 32] {
        let state = &mut self.state;
        self.blocks.finish::<8>(true, |b| compress(state, b));
        let mut out = [0u8; 32];
        for (o, s) in out.chunks_exact_mut(4).zip(self.state) {
            o.copy_from_slice(&s.to_be_bytes());
        }
        out
    }

    pub fn finish_224(self) -> [u8; 28] {
        let full = self.finish();
        let mut out = [0u8; 28];
        out.copy_from_slice(&full[..28]);
        out
    }

    #[cfg(test)]
    pub(crate) fn blocks_mut(&mut self) -> &mut Blocks<64> {
        &mut self.blocks
    }
}

#[inline(always)]
fn big_s0(x: u32) -> u32 {
    x.rotate_right(2) ^ x.rotate_right(13) ^ x.rotate_right(22)
}
#[inline(always)]
fn big_s1(x: u32) -> u32 {
    x.rotate_right(6) ^ x.rotate_right(11) ^ x.rotate_right(25)
}
#[inline(always)]
fn small_s0(x: u32) -> u32 {
    x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3)
}
#[inline(always)]
fn small_s1(x: u32) -> u32 {
    x.rotate_right(17) ^ x.rotate_right(19) ^ (x >> 10)
}

/// The message schedule, sixteen words at a time, in a 16-word ring.
struct Schedule([u32; 16]);

impl Schedule {
    #[inline(always)]
    fn new(block: &[u8]) -> Self {
        let mut w = [0u32; 16];
        for (w, bytes) in w.iter_mut().zip(block.chunks_exact(4)) {
            *w = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        Schedule(w)
    }

    /// Words `16 * group ..`, and the round constants still to add to
    /// them. For `group > 0` the ring is first extended in place (in order,
    /// each new word reads only words the recurrence wants: old ones still
    /// there, new ones already written).
    #[inline(always)]
    fn group(&mut self, group: usize) -> (&[u32; 16], &'static [u32]) {
        let w = &mut self.0;
        if group > 0 {
            for i in 0..16 {
                w[i] = w[i]
                    .wrapping_add(small_s1(w[(i + 14) & 15]))
                    .wrapping_add(w[(i + 9) & 15])
                    .wrapping_add(small_s0(w[(i + 1) & 15]));
            }
        }
        (w, &K[16 * group..16 * group + 16])
    }
}

pub(crate) fn compress(state: &mut [u32; 8], blocks: &[u8]) {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for block in blocks.chunks_exact(64) {
        let mut schedule = Schedule::new(block);
        let start = [a, b, c, d, e, f, g, h];

        macro_rules! r {
            ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $wk:expr, $i:expr) => {
                $h = $h
                    .wrapping_add($wk.1[$i])
                    .wrapping_add($wk.0[$i])
                    .wrapping_add($g ^ ($e & ($f ^ $g)))
                    .wrapping_add(big_s1($e));
                $d = $d.wrapping_add($h);
                $h = $h
                    .wrapping_add(big_s0($a))
                    .wrapping_add($b ^ (($a ^ $b) & ($b ^ $c)));
            };
        }
        macro_rules! r16 {
            ($wk:expr) => {
                r!(a, b, c, d, e, f, g, h, $wk, 0);
                r!(h, a, b, c, d, e, f, g, $wk, 1);
                r!(g, h, a, b, c, d, e, f, $wk, 2);
                r!(f, g, h, a, b, c, d, e, $wk, 3);
                r!(e, f, g, h, a, b, c, d, $wk, 4);
                r!(d, e, f, g, h, a, b, c, $wk, 5);
                r!(c, d, e, f, g, h, a, b, $wk, 6);
                r!(b, c, d, e, f, g, h, a, $wk, 7);
                r!(a, b, c, d, e, f, g, h, $wk, 8);
                r!(h, a, b, c, d, e, f, g, $wk, 9);
                r!(g, h, a, b, c, d, e, f, $wk, 10);
                r!(f, g, h, a, b, c, d, e, $wk, 11);
                r!(e, f, g, h, a, b, c, d, $wk, 12);
                r!(d, e, f, g, h, a, b, c, $wk, 13);
                r!(c, d, e, f, g, h, a, b, $wk, 14);
                r!(b, c, d, e, f, g, h, a, $wk, 15);
            };
        }

        for group in 0..4 {
            let wk = schedule.group(group);
            r16!(wk);
        }

        a = a.wrapping_add(start[0]);
        b = b.wrapping_add(start[1]);
        c = c.wrapping_add(start[2]);
        d = d.wrapping_add(start[3]);
        e = e.wrapping_add(start[4]);
        f = f.wrapping_add(start[5]);
        g = g.wrapping_add(start[6]);
        h = h.wrapping_add(start[7]);
    }
    *state = [a, b, c, d, e, f, g, h];
}
