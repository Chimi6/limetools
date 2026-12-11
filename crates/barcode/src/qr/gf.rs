//! Arithmetic in GF(256) with the QR polynomial x⁸ + x⁴ + x³ + x² + 1
//! (0x11d, generator α = 2), and Reed-Solomon decoding with errors and
//! erasures.
//!
//! A block of `n` codewords is the polynomial whose coefficient of
//! x^(n-1-k) is byte `k` (the first byte is the highest power), and the
//! generator's roots are α⁰ … α^(e-1) for `e` error correction codewords
//! (ISO/IEC 18004, 7.5.2). Decoding is the textbook path: syndromes,
//! Berlekamp-Massey started from the erasure locator (so `2·errors +
//! erasures ≤ e` is corrected), a Chien search for the roots, and Forney's
//! formula for the values; the result is checked by recomputing the
//! syndromes.

/// `EXP[i] = α^i` for `i` in `0..512` (doubled, so a sum of two logs needs
/// no reduction).
pub const EXP: [u8; 512] = {
    let mut t = [0u8; 512];
    let mut x: u16 = 1;
    let mut i = 0;
    while i < 512 {
        t[i] = x as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11d;
        }
        i += 1;
    }
    t
};

/// `LOG[x]` for `x` in `1..256` (`LOG[0]` is unused).
pub const LOG: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 255 {
        t[EXP[i] as usize] = i as u8;
        i += 1;
    }
    t
};

#[inline]
pub fn mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        EXP[LOG[a as usize] as usize + LOG[b as usize] as usize]
    }
}

#[inline]
pub fn div(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        EXP[LOG[a as usize] as usize + 255 - LOG[b as usize] as usize]
    }
}

/// α^i for any `i` (taken mod 255).
#[inline]
pub fn pow_a(i: usize) -> u8 {
    EXP[i % 255]
}

/// The most error correction codewords any QR or Micro QR block has.
const MAX_EC: usize = 68;
const LEN: usize = MAX_EC + 2;

fn syndromes(block: &[u8], ec: usize, s: &mut [u8; MAX_EC]) -> bool {
    let mut any = false;
    for (j, sj) in s.iter_mut().enumerate().take(ec) {
        // Horner at α^j.
        let a = pow_a(j);
        let mut v = 0u8;
        for &b in block.iter() {
            v = mul(v, a) ^ b;
        }
        *sj = v;
        any |= v != 0;
    }
    any
}

/// Corrects `block` (data then `ec` check codewords) in place. `erasures`
/// are byte positions known to be unreliable. `spare` codewords of the
/// check budget are held back against misdecodes (the standard's
/// "misdecode protection" for the smallest symbols). Returns the number of
/// bytes changed, or `None` when the block cannot be corrected.
pub fn correct(block: &mut [u8], ec: usize, erasures: &[usize], spare: usize) -> Option<usize> {
    let n = block.len();
    if ec == 0 {
        return Some(0);
    }
    if ec > MAX_EC || n > 255 || ec >= n {
        return None;
    }
    let mut s = [0u8; MAX_EC];
    if !syndromes(block, ec, &mut s) {
        return Some(0);
    }
    let rho = erasures.len();
    if rho + spare > ec {
        return None;
    }
    // Locators: X = α^(n-1-k) for byte k. Λ(x) starts as the erasure
    // locator Γ(x) = Π (1 + X x).
    let mut lam = [0u8; LEN];
    lam[0] = 1;
    for (deg, &k) in erasures.iter().enumerate() {
        if k >= n {
            return None;
        }
        let x = pow_a(n - 1 - k);
        for i in (1..=deg + 1).rev() {
            lam[i] ^= mul(lam[i - 1], x);
        }
    }
    let mut b = lam;
    let mut l = rho;
    let mut m = 1usize;
    let mut bb = 1u8;
    for r in rho..ec {
        let mut d = s[r];
        for i in 1..=l.min(r) {
            d ^= mul(lam[i], s[r - i]);
        }
        if d == 0 {
            m += 1;
            continue;
        }
        let coef = div(d, bb);
        let t = lam;
        for i in 0..LEN - m {
            if b[i] != 0 {
                lam[i + m] ^= mul(coef, b[i]);
            }
        }
        if 2 * l <= r + rho {
            l = r + 1 + rho - l;
            b = t;
            bb = d;
            m = 1;
        } else {
            m += 1;
        }
    }
    if l >= LEN || l < rho {
        return None;
    }
    // 2·errors + erasures within the budget less the held-back spare.
    let errors = l - rho;
    if 2 * errors + rho + spare > ec {
        return None;
    }
    // Ω(x) = S(x) Λ(x) mod x^ec.
    let mut omega = [0u8; MAX_EC];
    for (i, o) in omega.iter_mut().enumerate().take(ec) {
        let mut v = 0u8;
        for j in 0..=i.min(l) {
            v ^= mul(lam[j], s[i - j]);
        }
        *o = v;
    }
    // Chien search over the block's positions.
    let mut found = 0usize;
    #[allow(clippy::needless_range_loop)] // k is the position as well
    for k in 0..n {
        let p = n - 1 - k; // X = α^p, X⁻¹ = α^(255-p)
        let xinv = pow_a(255 - p);
        let mut v = 0u8;
        let mut xp = 1u8;
        for &c in lam.iter().take(l + 1) {
            v ^= mul(c, xp);
            xp = mul(xp, xinv);
        }
        if v != 0 {
            continue;
        }
        found += 1;
        // Forney: e = X · Ω(X⁻¹) / Λ'(X⁻¹); Λ' keeps the odd terms.
        let mut num = 0u8;
        let mut xp = 1u8;
        for &c in omega.iter().take(ec) {
            num ^= mul(c, xp);
            xp = mul(xp, xinv);
        }
        let mut den = 0u8;
        let x2 = mul(xinv, xinv);
        let mut xp = 1u8;
        let mut i = 1;
        while i <= l {
            den ^= mul(lam[i], xp);
            xp = mul(xp, x2);
            i += 2;
        }
        if den == 0 {
            return None;
        }
        block[k] ^= mul(pow_a(p), div(num, den));
    }
    if found != l {
        return None;
    }
    if syndromes(block, ec, &mut s) {
        return None;
    }
    Some(l)
}

/// The `ec` check codewords for `data` (the remainder of data·x^ec divided
/// by the generator). For the tests (the encoder has its own,
/// `crate::encode::qr`).
#[cfg(test)]
pub fn encode(data: &[u8], ec: usize) -> alloc::vec::Vec<u8> {
    // Generator Π (x - α^i), highest power first, monic.
    let mut g = alloc::vec![1u8];
    for i in 0..ec {
        let mut next = alloc::vec![0u8; g.len() + 1];
        for (j, &c) in g.iter().enumerate() {
            next[j] ^= c;
            next[j + 1] ^= mul(c, pow_a(i));
        }
        g = next;
    }
    let mut rem = alloc::vec![0u8; ec];
    for &d in data {
        let f = d ^ rem[0];
        rem.remove(0);
        rem.push(0);
        for (j, r) in rem.iter_mut().enumerate() {
            *r ^= mul(g[j + 1], f);
        }
    }
    rem
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn codeword(n: usize, ec: usize, seed: u32) -> Vec<u8> {
        let mut x = seed;
        let mut data: Vec<u8> = (0..n - ec)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (x >> 16) as u8
            })
            .collect();
        let check = encode(&data, ec);
        data.extend(check);
        data
    }

    #[test]
    fn tables() {
        assert_eq!(EXP[0], 1);
        assert_eq!(EXP[8], 0x1d);
        assert_eq!(mul(3, 7), 9);
        for a in 1..=255u8 {
            assert_eq!(div(mul(a, 77), 77), a);
        }
    }

    #[test]
    fn clean_block_is_untouched() {
        let mut c = codeword(26, 10, 1);
        assert_eq!(correct(&mut c, 10, &[], 0), Some(0));
    }

    #[test]
    fn corrects_errors_up_to_half() {
        for seed in 0..50 {
            for (n, ec) in [(26usize, 10usize), (44, 28), (100, 30), (255, 68)] {
                let good = codeword(n, ec, seed);
                let mut bad = good.clone();
                for i in 0..ec / 2 {
                    let k = (i * 7 + seed as usize * 3) % n;
                    bad[k] ^= (1 + i + seed as usize) as u8 | 1;
                }
                assert!(
                    correct(&mut bad, ec, &[], 0).is_some(),
                    "n {n} ec {ec} seed {seed}"
                );
                assert_eq!(bad, good);
            }
        }
    }

    #[test]
    fn errors_and_erasures() {
        for seed in 0..30 {
            let (n, ec) = (70usize, 18usize);
            let good = codeword(n, ec, seed);
            let mut bad = good.clone();
            // 6 erasures (4 really wrong) and 6 errors: 2·6 + 6 = 18.
            let erasures: Vec<usize> = (0..6).map(|i| (i * 11 + seed as usize) % n).collect();
            for (i, &k) in erasures.iter().enumerate() {
                if i < 4 {
                    bad[k] ^= 0x5a;
                }
            }
            let mut placed = 0;
            let mut k = 3;
            while placed < 6 {
                k = (k + 13) % n;
                if !erasures.contains(&k) {
                    bad[k] ^= 0x33;
                    placed += 1;
                }
            }
            assert!(correct(&mut bad, ec, &erasures, 0).is_some(), "seed {seed}");
            assert_eq!(bad, good);
        }
    }

    #[test]
    fn too_many_errors_fail_or_stay_wrong() {
        let good = codeword(26, 10, 9);
        let mut bad = good.clone();
        for k in 0..8 {
            bad[k * 3] ^= 0x41;
        }
        if correct(&mut bad, 10, &[], 0).is_some() {
            assert_ne!(bad, good);
        }
        // With codewords held back, five errors no longer pass.
        let mut bad = good.clone();
        for k in 0..5 {
            bad[k * 4] ^= 0x11;
        }
        assert!(correct(&mut bad, 10, &[], 1).is_none());
    }
}
