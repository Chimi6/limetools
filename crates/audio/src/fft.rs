//! A complex FFT for power-of-two sizes: Stockham auto-sort, radix 4 with
//! one radix-2 pass when log2(n) is odd, in split (structure-of-arrays)
//! layout so the inner loops run over contiguous `f32` slices and vectorise
//! under SIMD128.
//!
//! Studied: the Stockham formulation as written up by OTFFT and in Van
//! Loan's *Computational Frameworks for the FFT*; FFTW's and pffft's
//! choice of split radix-4 passes. Written from those descriptions.
//!
//! The phase vocoder transforms real frames two at a time: one complex FFT
//! of `a + i b` gives both spectra (see [`split_pair`] and [`join_pair`]).

use std::f64::consts::PI;

/// Twiddles and scratch for one size. `forward` is in place on `(re, im)`.
pub struct Fft {
    n: usize,
    /// Per radix-4 pass: (w1, w2, w3) for each p, as re/im arrays.
    passes: Vec<Pass>,
    radix2_last: bool,
    sre: Vec<f32>,
    sim: Vec<f32>,
}

struct Pass {
    m: usize,
    w: [Vec<f32>; 6],
}

impl Fft {
    /// `n` must be a power of two, at least 2.
    pub fn new(n: usize) -> Fft {
        assert!(n >= 2 && n.is_power_of_two());
        let mut passes = Vec::new();
        let mut len = n;
        while len >= 4 {
            let m = len / 4;
            let mut w: [Vec<f32>; 6] = Default::default();
            for v in w.iter_mut() {
                v.reserve(m);
            }
            for p in 0..m {
                for k in 1..=3 {
                    let a = -2.0 * PI * (k * p) as f64 / len as f64;
                    w[2 * (k - 1)].push(a.cos() as f32);
                    w[2 * (k - 1) + 1].push(a.sin() as f32);
                }
            }
            passes.push(Pass { m, w });
            len /= 4;
        }
        Fft {
            n,
            passes,
            radix2_last: len == 2,
            sre: vec![0.0; n],
            sim: vec![0.0; n],
        }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// In-place forward transform, `X[k] = sum x[j] e^{-2 pi i jk/n}`.
    pub fn forward(&mut self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        let (re, im) = (&mut re[..n], &mut im[..n]);
        let mut sre = std::mem::take(&mut self.sre);
        let mut sim = std::mem::take(&mut self.sim);
        // Ping-pong between the caller's arrays and the scratch.
        let mut in_scratch = false;
        let mut s = 1;
        for pass in &self.passes {
            if in_scratch {
                radix4(pass, s, &sre, &sim, re, im);
            } else {
                radix4(pass, s, re, im, &mut sre, &mut sim);
            }
            in_scratch = !in_scratch;
            s *= 4;
        }
        if self.radix2_last {
            if in_scratch {
                radix2(s, &sre, &sim, re, im);
            } else {
                radix2(s, re, im, &mut sre, &mut sim);
            }
            in_scratch = !in_scratch;
        }
        if in_scratch {
            re.copy_from_slice(&sre);
            im.copy_from_slice(&sim);
        }
        self.sre = sre;
        self.sim = sim;
    }

    /// In-place inverse transform without the 1/n scale.
    pub fn inverse(&mut self, re: &mut [f32], im: &mut [f32]) {
        // ifft(x) = conj(fft(conj(x))), and conj is a swap of re and im
        // up to the roles: fft(im, re) computes exactly that.
        self.forward(im, re);
    }
}

#[inline(always)]
fn radix4(pass: &Pass, s: usize, xr: &[f32], xi: &[f32], yr: &mut [f32], yi: &mut [f32]) {
    if s < 4 {
        radix4_short(pass, s, xr, xi, yr, yi);
        return;
    }
    let m = pass.m;
    let [w1r, w1i, w2r, w2i, w3r, w3i] = &pass.w;
    for p in 0..m {
        let (c1, s1) = (w1r[p], w1i[p]);
        let (c2, s2) = (w2r[p], w2i[p]);
        let (c3, s3) = (w3r[p], w3i[p]);
        let a0 = s * p;
        let b0 = s * (p + m);
        let c0 = s * (p + 2 * m);
        let d0 = s * (p + 3 * m);
        let o = s * 4 * p;
        let (ar, ai) = (&xr[a0..a0 + s], &xi[a0..a0 + s]);
        let (br, bi) = (&xr[b0..b0 + s], &xi[b0..b0 + s]);
        let (cr, ci) = (&xr[c0..c0 + s], &xi[c0..c0 + s]);
        let (dr, di) = (&xr[d0..d0 + s], &xi[d0..d0 + s]);
        let (y0r, rest) = yr[o..o + 4 * s].split_at_mut(s);
        let (y1r, rest) = rest.split_at_mut(s);
        let (y2r, y3r) = rest.split_at_mut(s);
        let (y0i, rest) = yi[o..o + 4 * s].split_at_mut(s);
        let (y1i, rest) = rest.split_at_mut(s);
        let (y2i, y3i) = rest.split_at_mut(s);
        for q in 0..s {
            let apcr = ar[q] + cr[q];
            let apci = ai[q] + ci[q];
            let amcr = ar[q] - cr[q];
            let amci = ai[q] - ci[q];
            let bpdr = br[q] + dr[q];
            let bpdi = bi[q] + di[q];
            // -i (b - d)
            let jr = bi[q] - di[q];
            let ji = dr[q] - br[q];
            y0r[q] = apcr + bpdr;
            y0i[q] = apci + bpdi;
            let (t1r, t1i) = (amcr + jr, amci + ji);
            y1r[q] = t1r * c1 - t1i * s1;
            y1i[q] = t1r * s1 + t1i * c1;
            let (t2r, t2i) = (apcr - bpdr, apci - bpdi);
            y2r[q] = t2r * c2 - t2i * s2;
            y2i[q] = t2r * s2 + t2i * c2;
            let (t3r, t3i) = (amcr - jr, amci - ji);
            y3r[q] = t3r * c3 - t3i * s3;
            y3i[q] = t3r * s3 + t3i * c3;
        }
    }
}

/// The first passes (stride 1 or 2): the loop runs over p instead, so the
/// loads are contiguous and the inner loop is long.
#[inline(always)]
fn radix4_short(pass: &Pass, s: usize, xr: &[f32], xi: &[f32], yr: &mut [f32], yi: &mut [f32]) {
    let m = pass.m;
    let [w1r, w1i, w2r, w2i, w3r, w3i] = &pass.w;
    for q in 0..s {
        let n = 4 * m * s;
        let (xr, xi) = (&xr[..n], &xi[..n]);
        let (yr, yi) = (&mut yr[..n], &mut yi[..n]);
        for p in 0..m {
            let (a, b, c, d) = (
                q + s * p,
                q + s * (p + m),
                q + s * (p + 2 * m),
                q + s * (p + 3 * m),
            );
            let apcr = xr[a] + xr[c];
            let apci = xi[a] + xi[c];
            let amcr = xr[a] - xr[c];
            let amci = xi[a] - xi[c];
            let bpdr = xr[b] + xr[d];
            let bpdi = xi[b] + xi[d];
            let jr = xi[b] - xi[d];
            let ji = xr[d] - xr[b];
            let o = q + s * 4 * p;
            yr[o] = apcr + bpdr;
            yi[o] = apci + bpdi;
            let (t1r, t1i) = (amcr + jr, amci + ji);
            yr[o + s] = t1r * w1r[p] - t1i * w1i[p];
            yi[o + s] = t1r * w1i[p] + t1i * w1r[p];
            let (t2r, t2i) = (apcr - bpdr, apci - bpdi);
            yr[o + 2 * s] = t2r * w2r[p] - t2i * w2i[p];
            yi[o + 2 * s] = t2r * w2i[p] + t2i * w2r[p];
            let (t3r, t3i) = (amcr - jr, amci - ji);
            yr[o + 3 * s] = t3r * w3r[p] - t3i * w3i[p];
            yi[o + 3 * s] = t3r * w3i[p] + t3i * w3r[p];
        }
    }
}

#[inline(always)]
fn radix2(s: usize, xr: &[f32], xi: &[f32], yr: &mut [f32], yi: &mut [f32]) {
    let (ar, br) = xr[..2 * s].split_at(s);
    let (ai, bi) = xi[..2 * s].split_at(s);
    let (y0r, y1r) = yr[..2 * s].split_at_mut(s);
    let (y0i, y1i) = yi[..2 * s].split_at_mut(s);
    for q in 0..s {
        y0r[q] = ar[q] + br[q];
        y0i[q] = ai[q] + bi[q];
        y1r[q] = ar[q] - br[q];
        y1i[q] = ai[q] - bi[q];
    }
}

/// After `forward` on `a + i b` (two real signals), the spectra of `a` and
/// `b` for bins `0..=n/2`: `A[k] = (Z[k] + conj Z[n-k]) / 2`,
/// `B[k] = (Z[k] - conj Z[n-k]) / 2i`.
pub fn split_pair(
    zr: &[f32],
    zi: &[f32],
    a: (&mut [f32], &mut [f32]),
    b: (&mut [f32], &mut [f32]),
) {
    let n = zr.len();
    let half = n / 2;
    let (ar, ai) = a;
    let (br, bi) = b;
    for k in 0..=half {
        let j = (n - k) & (n - 1);
        let (pr, pi) = (zr[k], zi[k]);
        let (qr, qi) = (zr[j], -zi[j]); // conj Z[n-k]
        ar[k] = 0.5 * (pr + qr);
        ai[k] = 0.5 * (pi + qi);
        // (p - q) / 2i = -i (p - q) / 2
        br[k] = 0.5 * (pi - qi);
        bi[k] = -0.5 * (pr - qr);
    }
}

/// Builds Z = A + i B over all n bins from the half spectra (bins
/// `0..=n/2`) of two real signals, so that one inverse transform gives `a`
/// in the real part and `b` in the imaginary part.
pub fn join_pair(a: (&[f32], &[f32]), b: (&[f32], &[f32]), zr: &mut [f32], zi: &mut [f32]) {
    let n = zr.len();
    let half = n / 2;
    let (ar, ai) = a;
    let (br, bi) = b;
    for k in 0..=half {
        // Z[k] = A[k] + i B[k]
        zr[k] = ar[k] - bi[k];
        zi[k] = ai[k] + br[k];
    }
    for k in half + 1..n {
        let j = n - k;
        // A[k] = conj A[j], B[k] = conj B[j]; Z[k] = conj A[j] + i conj B[j]
        zr[k] = ar[j] + bi[j];
        zi[k] = -ai[j] + br[j];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dft(xr: &[f32], xi: &[f32]) -> (Vec<f64>, Vec<f64>) {
        let n = xr.len();
        let mut yr = vec![0.0; n];
        let mut yi = vec![0.0; n];
        for k in 0..n {
            for j in 0..n {
                let a = -2.0 * PI * ((j * k) % n) as f64 / n as f64;
                yr[k] += xr[j] as f64 * a.cos() - xi[j] as f64 * a.sin();
                yi[k] += xr[j] as f64 * a.sin() + xi[j] as f64 * a.cos();
            }
        }
        (yr, yi)
    }

    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                (s >> 8) as f32 / (1 << 24) as f32 - 0.5
            })
            .collect()
    }

    #[test]
    fn matches_the_dft_and_inverts() {
        for n in [2, 4, 8, 16, 32, 64, 128, 512, 1024] {
            let xr = noise(n, 1);
            let xi = noise(n, 2);
            let (er, ei) = dft(&xr, &xi);
            let mut fft = Fft::new(n);
            let (mut yr, mut yi) = (xr.clone(), xi.clone());
            fft.forward(&mut yr, &mut yi);
            let scale = (n as f64).sqrt();
            for k in 0..n {
                assert!(
                    (yr[k] as f64 - er[k]).abs() < 1e-5 * scale * 4.0,
                    "n={n} k={k}"
                );
                assert!(
                    (yi[k] as f64 - ei[k]).abs() < 1e-5 * scale * 4.0,
                    "n={n} k={k}"
                );
            }
            fft.inverse(&mut yr, &mut yi);
            for j in 0..n {
                assert!((yr[j] / n as f32 - xr[j]).abs() < 1e-5);
                assert!((yi[j] / n as f32 - xi[j]).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn pairs_of_real_signals() {
        let n = 64;
        let a = noise(n, 3);
        let b = noise(n, 4);
        let mut fft = Fft::new(n);
        let (mut zr, mut zi) = (a.clone(), b.clone());
        fft.forward(&mut zr, &mut zi);
        let h = n / 2 + 1;
        let (mut ar, mut ai, mut br, mut bi) =
            (vec![0.0; h], vec![0.0; h], vec![0.0; h], vec![0.0; h]);
        split_pair(&zr, &zi, (&mut ar, &mut ai), (&mut br, &mut bi));
        let (er, ei) = dft(&a, &vec![0.0; n]);
        for k in 0..h {
            assert!((ar[k] as f64 - er[k]).abs() < 1e-4 && (ai[k] as f64 - ei[k]).abs() < 1e-4);
        }
        let (er, ei) = dft(&b, &vec![0.0; n]);
        for k in 0..h {
            assert!((br[k] as f64 - er[k]).abs() < 1e-4 && (bi[k] as f64 - ei[k]).abs() < 1e-4);
        }
        join_pair((&ar, &ai), (&br, &bi), &mut zr, &mut zi);
        fft.inverse(&mut zr, &mut zi);
        for j in 0..n {
            assert!((zr[j] / n as f32 - a[j]).abs() < 1e-5);
            assert!((zi[j] / n as f32 - b[j]).abs() < 1e-5);
        }
    }
}
