//! SHA-1 (FIPS 180-4).
//!
//! All 80 rounds unrolled; the variables rotate by renaming, not by moving.
//! The message schedule lives in a ring of 16 words, extended one word per
//! round just before it is used. Ch is `d ^ (b & (c ^ d))` and Maj is
//! `(b & c) + (d & (b ^ c))` (disjoint bits, so `+` stands for `|` and
//! folds into the round's additions).

use crate::block::Blocks;

#[derive(Clone)]
pub struct Sha1 {
    state: [u32; 5],
    blocks: Blocks<64>,
}

impl Default for Sha1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha1 {
    pub const fn new() -> Self {
        Self {
            state: [
                0x6745_2301,
                0xefcd_ab89,
                0x98ba_dcfe,
                0x1032_5476,
                0xc3d2_e1f0,
            ],
            blocks: Blocks::new(),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        let state = &mut self.state;
        self.blocks.update(data, |b| compress(state, b));
    }

    pub fn finish(mut self) -> [u8; 20] {
        let state = &mut self.state;
        self.blocks.finish::<8>(true, |b| compress(state, b));
        let mut out = [0u8; 20];
        for (o, s) in out.chunks_exact_mut(4).zip(self.state) {
            o.copy_from_slice(&s.to_be_bytes());
        }
        out
    }

    #[cfg(test)]
    pub(crate) fn blocks_mut(&mut self) -> &mut Blocks<64> {
        &mut self.blocks
    }
}

pub(crate) fn compress(state: &mut [u32; 5], blocks: &[u8]) {
    let [mut a, mut b, mut c, mut d, mut e] = *state;
    for block in blocks.chunks_exact(64) {
        let mut x = [0u32; 16];
        for (w, bytes) in x.iter_mut().zip(block.chunks_exact(4)) {
            *w = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        let (aa, bb, cc, dd, ee) = (a, b, c, d, e);

        macro_rules! w {
            ($t:expr) => {{
                if $t >= 16 {
                    x[$t & 15] =
                        (x[($t + 13) & 15] ^ x[($t + 8) & 15] ^ x[($t + 2) & 15] ^ x[$t & 15])
                            .rotate_left(1);
                }
                x[$t & 15]
            }};
        }
        macro_rules! r {
            ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $t:expr, $f:ident) => {
                $e = $e
                    .wrapping_add(w!($t))
                    .wrapping_add($f!($b, $c, $d))
                    .wrapping_add($a.rotate_left(5));
                $b = $b.rotate_left(30);
            };
        }
        macro_rules! ch {
            ($b:ident, $c:ident, $d:ident) => {
                ($d ^ ($b & ($c ^ $d))).wrapping_add(0x5a82_7999)
            };
        }
        macro_rules! parity1 {
            ($b:ident, $c:ident, $d:ident) => {
                ($b ^ $c ^ $d).wrapping_add(0x6ed9_eba1)
            };
        }
        macro_rules! maj {
            ($b:ident, $c:ident, $d:ident) => {
                ($b & $c)
                    .wrapping_add($d & ($b ^ $c))
                    .wrapping_add(0x8f1b_bcdc)
            };
        }
        macro_rules! parity2 {
            ($b:ident, $c:ident, $d:ident) => {
                ($b ^ $c ^ $d).wrapping_add(0xca62_c1d6)
            };
        }
        macro_rules! r5 {
            ($t:expr, $f:ident) => {
                r!(a, b, c, d, e, $t, $f);
                r!(e, a, b, c, d, $t + 1, $f);
                r!(d, e, a, b, c, $t + 2, $f);
                r!(c, d, e, a, b, $t + 3, $f);
                r!(b, c, d, e, a, $t + 4, $f);
            };
        }

        r5!(0, ch);
        r5!(5, ch);
        r5!(10, ch);
        r5!(15, ch);
        r5!(20, parity1);
        r5!(25, parity1);
        r5!(30, parity1);
        r5!(35, parity1);
        r5!(40, maj);
        r5!(45, maj);
        r5!(50, maj);
        r5!(55, maj);
        r5!(60, parity2);
        r5!(65, parity2);
        r5!(70, parity2);
        r5!(75, parity2);

        a = a.wrapping_add(aa);
        b = b.wrapping_add(bb);
        c = c.wrapping_add(cc);
        d = d.wrapping_add(dd);
        e = e.wrapping_add(ee);
    }
    *state = [a, b, c, d, e];
}
