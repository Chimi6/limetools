//! AES-128 and AES-256 (FIPS 197) with CBC, as PDF encryption uses them:
//! a string or stream is a 16-byte IV followed by the CBC ciphertext of
//! the data with PKCS #7 padding. The tables are computed at compile time
//! (one forward and one inverse round table, rotated per row), so they
//! cost 2.5 KB and no start-up work.

const fn xtime(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

const fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut out = 0u8;
    while b != 0 {
        if b & 1 != 0 {
            out ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    out
}

const fn sboxes() -> ([u8; 256], [u8; 256]) {
    let mut forward = [0u8; 256];
    let mut inverse = [0u8; 256];
    let (mut p, mut q) = (1u8, 1u8);
    loop {
        // p times 3; q divided by 3, so q stays p's inverse.
        p = p ^ (p << 1) ^ if p & 0x80 != 0 { 0x1b } else { 0 };
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        forward[p as usize] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    forward[0] = 0x63;
    let mut i = 0;
    while i < 256 {
        inverse[forward[i] as usize] = i as u8;
        i += 1;
    }
    (forward, inverse)
}

const BOXES: ([u8; 256], [u8; 256]) = sboxes();
static SBOX: [u8; 256] = BOXES.0;
static INV_SBOX: [u8; 256] = BOXES.1;

const fn tables() -> ([u32; 256], [u32; 256]) {
    let mut te = [0u32; 256];
    let mut td = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let s = BOXES.0[i];
        te[i] = (mul(s, 2) as u32) << 24 | (s as u32) << 16 | (s as u32) << 8 | mul(s, 3) as u32;
        let v = BOXES.1[i];
        td[i] = (mul(v, 14) as u32) << 24
            | (mul(v, 9) as u32) << 16
            | (mul(v, 13) as u32) << 8
            | mul(v, 11) as u32;
        i += 1;
    }
    (te, td)
}

const TABLES: ([u32; 256], [u32; 256]) = tables();
static TE: [u32; 256] = TABLES.0;
static TD: [u32; 256] = TABLES.1;

/// An expanded AES-128 or AES-256 key.
#[derive(Clone)]
pub struct Aes {
    rounds: usize,
    encrypt: [u32; 60],
    decrypt: [u32; 60],
}

#[inline(always)]
fn sub_word(w: u32) -> u32 {
    (SBOX[(w >> 24) as usize] as u32) << 24
        | (SBOX[(w >> 16) as usize & 255] as u32) << 16
        | (SBOX[(w >> 8) as usize & 255] as u32) << 8
        | SBOX[w as usize & 255] as u32
}

impl Aes {
    /// A key of 16 or 32 bytes; other lengths are refused.
    pub fn new(key: &[u8]) -> Option<Aes> {
        let nk = match key.len() {
            16 => 4,
            32 => 8,
            _ => return None,
        };
        let rounds = nk + 6;
        let total = 4 * (rounds + 1);
        let mut w = [0u32; 60];
        for i in 0..nk {
            w[i] = u32::from_be_bytes(key[4 * i..4 * i + 4].try_into().ok()?);
        }
        let mut rcon = 1u8;
        for i in nk..total {
            let mut t = w[i - 1];
            if i % nk == 0 {
                t = sub_word(t.rotate_left(8)) ^ (rcon as u32) << 24;
                rcon = xtime(rcon);
            } else if nk > 6 && i % nk == 4 {
                t = sub_word(t);
            }
            w[i] = w[i - nk] ^ t;
        }
        // The equivalent inverse cipher's keys: rounds reversed, the inner
        // ones through InvMixColumns.
        let mut d = [0u32; 60];
        for round in 0..=rounds {
            for c in 0..4 {
                let k = w[4 * (rounds - round) + c];
                d[4 * round + c] = if round == 0 || round == rounds {
                    k
                } else {
                    TD[SBOX[(k >> 24) as usize] as usize]
                        ^ TD[SBOX[(k >> 16) as usize & 255] as usize].rotate_right(8)
                        ^ TD[SBOX[(k >> 8) as usize & 255] as usize].rotate_right(16)
                        ^ TD[SBOX[k as usize & 255] as usize].rotate_right(24)
                };
            }
        }
        Some(Aes {
            rounds,
            encrypt: w,
            decrypt: d,
        })
    }

    pub fn encrypt_block(&self, block: &mut [u8; 16]) {
        let k = &self.encrypt;
        let mut s = load(block, k, 0);
        for round in 1..self.rounds {
            let r = 4 * round;
            s = [
                TE[(s[0] >> 24) as usize]
                    ^ TE[(s[1] >> 16) as usize & 255].rotate_right(8)
                    ^ TE[(s[2] >> 8) as usize & 255].rotate_right(16)
                    ^ TE[s[3] as usize & 255].rotate_right(24)
                    ^ k[r],
                TE[(s[1] >> 24) as usize]
                    ^ TE[(s[2] >> 16) as usize & 255].rotate_right(8)
                    ^ TE[(s[3] >> 8) as usize & 255].rotate_right(16)
                    ^ TE[s[0] as usize & 255].rotate_right(24)
                    ^ k[r + 1],
                TE[(s[2] >> 24) as usize]
                    ^ TE[(s[3] >> 16) as usize & 255].rotate_right(8)
                    ^ TE[(s[0] >> 8) as usize & 255].rotate_right(16)
                    ^ TE[s[1] as usize & 255].rotate_right(24)
                    ^ k[r + 2],
                TE[(s[3] >> 24) as usize]
                    ^ TE[(s[0] >> 16) as usize & 255].rotate_right(8)
                    ^ TE[(s[1] >> 8) as usize & 255].rotate_right(16)
                    ^ TE[s[2] as usize & 255].rotate_right(24)
                    ^ k[r + 3],
            ];
        }
        let r = 4 * self.rounds;
        for c in 0..4 {
            let w = (SBOX[(s[c] >> 24) as usize] as u32) << 24
                | (SBOX[(s[(c + 1) & 3] >> 16) as usize & 255] as u32) << 16
                | (SBOX[(s[(c + 2) & 3] >> 8) as usize & 255] as u32) << 8
                | SBOX[s[(c + 3) & 3] as usize & 255] as u32;
            block[4 * c..4 * c + 4].copy_from_slice(&(w ^ k[r + c]).to_be_bytes());
        }
    }

    pub fn decrypt_block(&self, block: &mut [u8; 16]) {
        let k = &self.decrypt;
        let mut s = load(block, k, 0);
        for round in 1..self.rounds {
            let r = 4 * round;
            s = [
                TD[(s[0] >> 24) as usize]
                    ^ TD[(s[3] >> 16) as usize & 255].rotate_right(8)
                    ^ TD[(s[2] >> 8) as usize & 255].rotate_right(16)
                    ^ TD[s[1] as usize & 255].rotate_right(24)
                    ^ k[r],
                TD[(s[1] >> 24) as usize]
                    ^ TD[(s[0] >> 16) as usize & 255].rotate_right(8)
                    ^ TD[(s[3] >> 8) as usize & 255].rotate_right(16)
                    ^ TD[s[2] as usize & 255].rotate_right(24)
                    ^ k[r + 1],
                TD[(s[2] >> 24) as usize]
                    ^ TD[(s[1] >> 16) as usize & 255].rotate_right(8)
                    ^ TD[(s[0] >> 8) as usize & 255].rotate_right(16)
                    ^ TD[s[3] as usize & 255].rotate_right(24)
                    ^ k[r + 2],
                TD[(s[3] >> 24) as usize]
                    ^ TD[(s[2] >> 16) as usize & 255].rotate_right(8)
                    ^ TD[(s[1] >> 8) as usize & 255].rotate_right(16)
                    ^ TD[s[0] as usize & 255].rotate_right(24)
                    ^ k[r + 3],
            ];
        }
        let r = 4 * self.rounds;
        for c in 0..4 {
            let w = (INV_SBOX[(s[c] >> 24) as usize] as u32) << 24
                | (INV_SBOX[(s[(c + 3) & 3] >> 16) as usize & 255] as u32) << 16
                | (INV_SBOX[(s[(c + 2) & 3] >> 8) as usize & 255] as u32) << 8
                | INV_SBOX[s[(c + 1) & 3] as usize & 255] as u32;
            block[4 * c..4 * c + 4].copy_from_slice(&(w ^ k[r + c]).to_be_bytes());
        }
    }

    /// CBC encryption in place of whole blocks (no padding added).
    pub fn cbc_encrypt(&self, iv: &[u8; 16], data: &mut [u8]) {
        let mut previous = *iv;
        for chunk in data.chunks_exact_mut(16) {
            let mut block = [0u8; 16];
            for i in 0..16 {
                block[i] = chunk[i] ^ previous[i];
            }
            self.encrypt_block(&mut block);
            chunk.copy_from_slice(&block);
            previous = block;
        }
    }

    /// CBC decryption in place of whole blocks (padding left in).
    pub fn cbc_decrypt(&self, iv: &[u8; 16], data: &mut [u8]) {
        let mut previous = *iv;
        for chunk in data.chunks_exact_mut(16) {
            let mut block: [u8; 16] = (&*chunk).try_into().expect("16 bytes");
            let cipher = block;
            self.decrypt_block(&mut block);
            for i in 0..16 {
                chunk[i] = block[i] ^ previous[i];
            }
            previous = cipher;
        }
    }
}

fn load(block: &[u8; 16], k: &[u32; 60], at: usize) -> [u32; 4] {
    let word = |c: usize| {
        u32::from_be_bytes([
            block[4 * c],
            block[4 * c + 1],
            block[4 * c + 2],
            block[4 * c + 3],
        ]) ^ k[at + c]
    };
    [word(0), word(1), word(2), word(3)]
}

/// Decrypts a PDF AES string or stream: the IV, then CBC data with PKCS #7
/// padding. Damaged padding (some producers write none) keeps the bytes.
pub fn decrypt_pdf(key: &[u8], data: &[u8]) -> Vec<u8> {
    let Some(aes) = Aes::new(key) else {
        return Vec::new();
    };
    if data.len() < 16 {
        return Vec::new();
    }
    let iv: [u8; 16] = data[..16].try_into().expect("16 bytes");
    let whole = (data.len() - 16) / 16 * 16;
    let mut out = data[16..16 + whole].to_vec();
    aes.cbc_decrypt(&iv, &mut out);
    if let Some(&pad) = out.last() {
        let pad = pad as usize;
        if (1..=16).contains(&pad)
            && pad <= out.len()
            && out[out.len() - pad..].iter().all(|&b| b as usize == pad)
        {
            out.truncate(out.len() - pad);
        }
    }
    out
}

/// Encrypts for a PDF: `iv`, then CBC data with PKCS #7 padding.
pub fn encrypt_pdf(key: &[u8], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let aes = Aes::new(key).expect("a 16- or 32-byte key");
    let pad = 16 - data.len() % 16;
    let mut out = Vec::with_capacity(16 + data.len() + pad);
    out.extend_from_slice(iv);
    out.extend_from_slice(data);
    out.resize(16 + data.len() + pad, pad as u8);
    aes.cbc_encrypt(iv, &mut out[16..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn fips_197_appendix_c() {
        let plain: [u8; 16] = unhex("00112233445566778899aabbccddeeff")
            .try_into()
            .unwrap();
        for (key, cipher) in [
            (
                "000102030405060708090a0b0c0d0e0f",
                "69c4e0d86a7b0430d8cdb78070b4c55a",
            ),
            (
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
                "8ea2b7ca516745bfeafc49904b496089",
            ),
        ] {
            let aes = Aes::new(&unhex(key)).unwrap();
            let mut block = plain;
            aes.encrypt_block(&mut block);
            assert_eq!(block.to_vec(), unhex(cipher));
            aes.decrypt_block(&mut block);
            assert_eq!(block, plain);
        }
    }

    #[test]
    fn cbc_round_trips_with_padding() {
        let key = [7u8; 32];
        let iv = [3u8; 16];
        for len in [0, 1, 15, 16, 17, 100] {
            let data: Vec<u8> = (0..len as u8).collect();
            let sealed = encrypt_pdf(&key, &iv, &data);
            assert_eq!(sealed.len() % 16, 0);
            assert_eq!(decrypt_pdf(&key, &sealed), data);
        }
    }
}
