//! The buffering every block hash shares: bytes held back until a whole
//! block is there, the running length, and Merkle-Damgård padding.

/// Up to one partial block of input and the total length so far.
#[derive(Clone)]
pub(crate) struct Blocks<const B: usize> {
    buf: [u8; B],
    fill: usize,
    /// Bytes hashed, modulo 2^64. The length field of MD5, SHA-1 and SHA-2
    /// is the length in bits, so its top three bits come from `len >> 61`.
    len: u64,
}

impl<const B: usize> Blocks<B> {
    pub(crate) const fn new() -> Self {
        Self {
            buf: [0; B],
            fill: 0,
            len: 0,
        }
    }

    /// Feeds `data`. `compress` gets whole blocks: a run of several, straight
    /// from `data`, whenever the input allows (its length is always a multiple
    /// of `B`), so the state stays in registers across them.
    #[inline(always)]
    pub(crate) fn update(&mut self, mut data: &[u8], mut compress: impl FnMut(&[u8])) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.fill > 0 {
            let take = (B - self.fill).min(data.len());
            self.buf[self.fill..self.fill + take].copy_from_slice(&data[..take]);
            self.fill += take;
            data = &data[take..];
            if self.fill < B {
                return;
            }
            compress(&self.buf);
            self.fill = 0;
        }
        let whole = data.len() / B * B;
        if whole > 0 {
            compress(&data[..whole]);
        }
        let rest = &data[whole..];
        self.buf[..rest.len()].copy_from_slice(rest);
        self.fill = rest.len();
    }

    /// Pads and compresses the last block or two: `0x80`, zeros, then the
    /// length in bits in the last `L` bytes, big- or little-endian (MD5).
    #[inline(always)]
    pub(crate) fn finish<const L: usize>(
        &mut self,
        big_endian: bool,
        mut compress: impl FnMut(&[u8]),
    ) {
        let bits = (self.len as u128) << 3;
        let mut field = [0u8; L];
        for (i, byte) in field.iter_mut().enumerate() {
            let shift = if big_endian { 8 * (L - 1 - i) } else { 8 * i };
            *byte = (bits >> shift) as u8;
        }
        let fill = self.fill;
        self.buf[fill] = 0x80;
        self.buf[fill + 1..].fill(0);
        if fill + 1 > B - L {
            compress(&self.buf);
            self.buf.fill(0);
        }
        self.buf[B - L..].copy_from_slice(&field);
        compress(&self.buf);
        self.fill = 0;
    }

    /// Bytes hashed so far (modulo 2^64).
    #[cfg(test)]
    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Test hook: pretend `len` bytes were hashed before, so the length
    /// field past 2^32 and 2^61 bytes can be tested without hashing that
    /// much. Only whole blocks keep the buffer consistent.
    #[cfg(test)]
    pub(crate) fn set_len(&mut self, len: u64) {
        self.len = len;
    }
}
