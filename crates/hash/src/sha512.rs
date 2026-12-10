//! SHA-512 and SHA-384 (FIPS 180-4).
//!
//! The same shape as `sha256`: sixteen rounds unrolled at a time over a
//! 16-word ring of schedule words, renamed rather than moved. WebAssembly
//! has 64-bit integers and rotates, so SHA-512 runs at full width there,
//! and per byte it is the fastest of the SHA-2 functions.

use crate::block::Blocks;

#[rustfmt::skip]
const K: [u64; 80] = [
    0x428a_2f98_d728_ae22, 0x7137_4491_23ef_65cd, 0xb5c0_fbcf_ec4d_3b2f, 0xe9b5_dba5_8189_dbbc,
    0x3956_c25b_f348_b538, 0x59f1_11f1_b605_d019, 0x923f_82a4_af19_4f9b, 0xab1c_5ed5_da6d_8118,
    0xd807_aa98_a303_0242, 0x1283_5b01_4570_6fbe, 0x2431_85be_4ee4_b28c, 0x550c_7dc3_d5ff_b4e2,
    0x72be_5d74_f27b_896f, 0x80de_b1fe_3b16_96b1, 0x9bdc_06a7_25c7_1235, 0xc19b_f174_cf69_2694,
    0xe49b_69c1_9ef1_4ad2, 0xefbe_4786_384f_25e3, 0x0fc1_9dc6_8b8c_d5b5, 0x240c_a1cc_77ac_9c65,
    0x2de9_2c6f_592b_0275, 0x4a74_84aa_6ea6_e483, 0x5cb0_a9dc_bd41_fbd4, 0x76f9_88da_8311_53b5,
    0x983e_5152_ee66_dfab, 0xa831_c66d_2db4_3210, 0xb003_27c8_98fb_213f, 0xbf59_7fc7_beef_0ee4,
    0xc6e0_0bf3_3da8_8fc2, 0xd5a7_9147_930a_a725, 0x06ca_6351_e003_826f, 0x1429_2967_0a0e_6e70,
    0x27b7_0a85_46d2_2ffc, 0x2e1b_2138_5c26_c926, 0x4d2c_6dfc_5ac4_2aed, 0x5338_0d13_9d95_b3df,
    0x650a_7354_8baf_63de, 0x766a_0abb_3c77_b2a8, 0x81c2_c92e_47ed_aee6, 0x9272_2c85_1482_353b,
    0xa2bf_e8a1_4cf1_0364, 0xa81a_664b_bc42_3001, 0xc24b_8b70_d0f8_9791, 0xc76c_51a3_0654_be30,
    0xd192_e819_d6ef_5218, 0xd699_0624_5565_a910, 0xf40e_3585_5771_202a, 0x106a_a070_32bb_d1b8,
    0x19a4_c116_b8d2_d0c8, 0x1e37_6c08_5141_ab53, 0x2748_774c_df8e_eb99, 0x34b0_bcb5_e19b_48a8,
    0x391c_0cb3_c5c9_5a63, 0x4ed8_aa4a_e341_8acb, 0x5b9c_ca4f_7763_e373, 0x682e_6ff3_d6b2_b8a3,
    0x748f_82ee_5def_b2fc, 0x78a5_636f_4317_2f60, 0x84c8_7814_a1f0_ab72, 0x8cc7_0208_1a64_39ec,
    0x90be_fffa_2363_1e28, 0xa450_6ceb_de82_bde9, 0xbef9_a3f7_b2c6_7915, 0xc671_78f2_e372_532b,
    0xca27_3ece_ea26_619c, 0xd186_b8c7_21c0_c207, 0xeada_7dd6_cde0_eb1e, 0xf57d_4f7f_ee6e_d178,
    0x06f0_67aa_7217_6fba, 0x0a63_7dc5_a2c8_98a6, 0x113f_9804_bef9_0dae, 0x1b71_0b35_131c_471b,
    0x28db_77f5_2304_7d84, 0x32ca_ab7b_40c7_2493, 0x3c9e_be0a_15c9_bebc, 0x431d_67c4_9c10_0d4c,
    0x4cc5_d4be_cb3e_42b6, 0x597f_299c_fc65_7e2a, 0x5fcb_6fab_3ad6_faec, 0x6c44_198c_4a47_5817,
];

#[rustfmt::skip]
const IV_512: [u64; 8] = [
    0x6a09_e667_f3bc_c908, 0xbb67_ae85_84ca_a73b, 0x3c6e_f372_fe94_f82b, 0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1, 0x9b05_688c_2b3e_6c1f, 0x1f83_d9ab_fb41_bd6b, 0x5be0_cd19_137e_2179,
];
#[rustfmt::skip]
const IV_384: [u64; 8] = [
    0xcbbb_9d5d_c105_9ed8, 0x629a_292a_367c_d507, 0x9159_015a_3070_dd17, 0x152f_ecd8_f70e_5939,
    0x6733_2667_ffc0_0b31, 0x8eb4_4a87_6858_1511, 0xdb0c_2e0d_64f9_8fa7, 0x47b5_481d_befa_4fa4,
];

/// SHA-512, or SHA-384 (another start value, the output cut to 48 bytes).
#[derive(Clone)]
pub struct Sha512 {
    state: [u64; 8],
    blocks: Blocks<128>,
}

impl Default for Sha512 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha512 {
    pub const fn new() -> Self {
        Self {
            state: IV_512,
            blocks: Blocks::new(),
        }
    }

    /// A SHA-384 hasher; `finish_384` returns its digest.
    pub const fn new_384() -> Self {
        Self {
            state: IV_384,
            blocks: Blocks::new(),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        let state = &mut self.state;
        self.blocks.update(data, |b| compress(state, b));
    }

    pub fn finish(mut self) -> [u8; 64] {
        let state = &mut self.state;
        self.blocks.finish::<16>(true, |b| compress(state, b));
        let mut out = [0u8; 64];
        for (o, s) in out.chunks_exact_mut(8).zip(self.state) {
            o.copy_from_slice(&s.to_be_bytes());
        }
        out
    }

    pub fn finish_384(self) -> [u8; 48] {
        let full = self.finish();
        let mut out = [0u8; 48];
        out.copy_from_slice(&full[..48]);
        out
    }

    #[cfg(test)]
    pub(crate) fn blocks_mut(&mut self) -> &mut Blocks<128> {
        &mut self.blocks
    }
}

#[inline(always)]
fn big_s0(x: u64) -> u64 {
    x.rotate_right(28) ^ x.rotate_right(34) ^ x.rotate_right(39)
}
#[inline(always)]
fn big_s1(x: u64) -> u64 {
    x.rotate_right(14) ^ x.rotate_right(18) ^ x.rotate_right(41)
}
#[inline(always)]
fn small_s0(x: u64) -> u64 {
    x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7)
}
#[inline(always)]
fn small_s1(x: u64) -> u64 {
    x.rotate_right(19) ^ x.rotate_right(61) ^ (x >> 6)
}

pub(crate) fn compress(state: &mut [u64; 8], blocks: &[u8]) {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for block in blocks.chunks_exact(128) {
        let mut w = [0u64; 16];
        for (w, bytes) in w.iter_mut().zip(block.chunks_exact(8)) {
            *w = u64::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
        }
        let start = [a, b, c, d, e, f, g, h];

        macro_rules! r {
            ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $k:expr, $i:expr) => {
                $h = $h
                    .wrapping_add($k[$i])
                    .wrapping_add(w[$i])
                    .wrapping_add($g ^ ($e & ($f ^ $g)))
                    .wrapping_add(big_s1($e));
                $d = $d.wrapping_add($h);
                $h = $h
                    .wrapping_add(big_s0($a))
                    .wrapping_add($b ^ (($a ^ $b) & ($b ^ $c)));
            };
        }
        macro_rules! r16 {
            ($k:expr) => {
                r!(a, b, c, d, e, f, g, h, $k, 0);
                r!(h, a, b, c, d, e, f, g, $k, 1);
                r!(g, h, a, b, c, d, e, f, $k, 2);
                r!(f, g, h, a, b, c, d, e, $k, 3);
                r!(e, f, g, h, a, b, c, d, $k, 4);
                r!(d, e, f, g, h, a, b, c, $k, 5);
                r!(c, d, e, f, g, h, a, b, $k, 6);
                r!(b, c, d, e, f, g, h, a, $k, 7);
                r!(a, b, c, d, e, f, g, h, $k, 8);
                r!(h, a, b, c, d, e, f, g, $k, 9);
                r!(g, h, a, b, c, d, e, f, $k, 10);
                r!(f, g, h, a, b, c, d, e, $k, 11);
                r!(e, f, g, h, a, b, c, d, $k, 12);
                r!(d, e, f, g, h, a, b, c, $k, 13);
                r!(c, d, e, f, g, h, a, b, $k, 14);
                r!(b, c, d, e, f, g, h, a, $k, 15);
            };
        }

        for (group, k) in K.chunks_exact(16).enumerate() {
            if group > 0 {
                for i in 0..16 {
                    w[i] = w[i]
                        .wrapping_add(small_s1(w[(i + 14) & 15]))
                        .wrapping_add(w[(i + 9) & 15])
                        .wrapping_add(small_s0(w[(i + 1) & 15]));
                }
            }
            r16!(k);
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
