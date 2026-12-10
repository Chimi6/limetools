//! CRC-32 (the IEEE 802.3 / zlib / PNG / ZIP / SFV checksum: reflected,
//! polynomial `0xEDB88320`, start and final XOR `0xFFFFFFFF`).
//!
//! Slicing-by-16: sixteen 256-entry tables let sixteen bytes be folded in
//! with sixteen independent lookups instead of a chain of sixteen. The
//! tables (16 KB) are built when a hasher is made, about 4,000 cheap steps,
//! rather than stored in the module, where they would be most of its size.
//! WebAssembly has no carry-less multiply, so the PCLMULQDQ folding native
//! libraries use is not available.

use alloc::boxed::Box;

const POLY: u32 = 0xedb8_8320;
const SLICES: usize = 16;

#[derive(Clone)]
pub struct Crc32 {
    crc: u32,
    tables: Box<[[u32; 256]; SLICES]>,
}

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32 {
    pub fn new() -> Self {
        let mut tables = Box::new([[0u32; 256]; SLICES]);
        for i in 0..256u32 {
            let mut c = i;
            for _ in 0..8 {
                c = (c >> 1) ^ (POLY & (c & 1).wrapping_neg());
            }
            tables[0][i as usize] = c;
        }
        for k in 1..SLICES {
            for i in 0..256 {
                let prev = tables[k - 1][i];
                tables[k][i] = (prev >> 8) ^ tables[0][(prev & 0xff) as usize];
            }
        }
        Self { crc: !0, tables }
    }

    pub fn update(&mut self, data: &[u8]) {
        let t = &*self.tables;
        let mut crc = self.crc;
        let mut chunks = data.chunks_exact(SLICES);
        for c in &mut chunks {
            let w0 = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) ^ crc;
            let w1 = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
            let w2 = u32::from_le_bytes([c[8], c[9], c[10], c[11]]);
            let w3 = u32::from_le_bytes([c[12], c[13], c[14], c[15]]);
            crc = t[15][(w0 & 0xff) as usize]
                ^ t[14][((w0 >> 8) & 0xff) as usize]
                ^ t[13][((w0 >> 16) & 0xff) as usize]
                ^ t[12][(w0 >> 24) as usize]
                ^ t[11][(w1 & 0xff) as usize]
                ^ t[10][((w1 >> 8) & 0xff) as usize]
                ^ t[9][((w1 >> 16) & 0xff) as usize]
                ^ t[8][(w1 >> 24) as usize]
                ^ t[7][(w2 & 0xff) as usize]
                ^ t[6][((w2 >> 8) & 0xff) as usize]
                ^ t[5][((w2 >> 16) & 0xff) as usize]
                ^ t[4][(w2 >> 24) as usize]
                ^ t[3][(w3 & 0xff) as usize]
                ^ t[2][((w3 >> 8) & 0xff) as usize]
                ^ t[1][((w3 >> 16) & 0xff) as usize]
                ^ t[0][(w3 >> 24) as usize];
        }
        for &byte in chunks.remainder() {
            crc = (crc >> 8) ^ t[0][((crc ^ byte as u32) & 0xff) as usize];
        }
        self.crc = crc;
    }

    /// The checksum, big-endian (the order `crc32` tools print it in).
    pub fn finish(self) -> [u8; 4] {
        (!self.crc).to_be_bytes()
    }
}
