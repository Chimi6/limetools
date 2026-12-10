//! Test-only tools: a GIF decoder that composites frames the way browsers
//! do, image quality metrics, and synthetic test frames. Never part of the
//! shipped module (feature `testkit`).

use alloc::vec;
use alloc::vec::Vec;

/// One composited frame of a decoded GIF.
#[derive(Clone, Debug)]
pub struct DecodedFrame {
    /// The whole picture as the viewer sees it while this frame is up.
    pub rgba: Vec<u8>,
    pub delay_cs: u16,
    pub disposal: u8,
    /// `left, top, width, height` of the frame's own rectangle.
    pub rect: [u16; 4],
    pub has_local_palette: bool,
    pub transparent: Option<u8>,
}

/// A decoded GIF.
#[derive(Clone, Debug)]
pub struct Decoded {
    pub width: usize,
    pub height: usize,
    /// The NETSCAPE2.0 loop count, if present (0 = forever).
    pub repeat: Option<u16>,
    pub global_palette: Option<Vec<[u8; 3]>>,
    pub frames: Vec<DecodedFrame>,
}

fn u16_at(d: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*d.get(i)?, *d.get(i + 1)?]))
}

fn read_table(d: &[u8], pos: &mut usize, bits: u8) -> Option<Vec<[u8; 3]>> {
    let n = 1usize << (bits + 1);
    let t = d.get(*pos..*pos + 3 * n)?;
    *pos += 3 * n;
    Some(t.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
}

fn skip_blocks(d: &[u8], pos: &mut usize) -> Option<()> {
    loop {
        let len = *d.get(*pos)? as usize;
        *pos += 1;
        if len == 0 {
            return Some(());
        }
        *pos += len;
    }
}

/// Decodes a GIF, compositing every frame onto a transparent canvas with
/// the disposal methods applied (1 keep, 2 restore to transparent, 3
/// restore to previous). Interlaced frames are supported. `None` on any
/// malformed input.
pub fn decode_gif(d: &[u8]) -> Option<Decoded> {
    if d.get(..6)? != b"GIF89a" && d.get(..6)? != b"GIF87a" {
        return None;
    }
    let width = u16_at(d, 6)? as usize;
    let height = u16_at(d, 8)? as usize;
    let flags = *d.get(10)?;
    let mut pos = 13;
    let global_palette = if flags & 0x80 != 0 {
        Some(read_table(d, &mut pos, flags & 7)?)
    } else {
        None
    };
    let mut canvas = vec![0u8; width * height * 4];
    let mut frames = Vec::new();
    let mut repeat = None;
    let (mut delay, mut disposal, mut transparent) = (0u16, 0u8, None);
    loop {
        match *d.get(pos)? {
            0x3b => break,
            0x21 => {
                let label = *d.get(pos + 1)?;
                pos += 2;
                if label == 0xf9 {
                    let packed = *d.get(pos + 1)?;
                    disposal = (packed >> 2) & 7;
                    delay = u16_at(d, pos + 2)?;
                    transparent = if packed & 1 != 0 {
                        Some(*d.get(pos + 4)?)
                    } else {
                        None
                    };
                } else if label == 0xff && d.get(pos + 1..pos + 12)? == b"NETSCAPE2.0" {
                    repeat = Some(u16_at(d, pos + 14)?);
                }
                skip_blocks(d, &mut pos)?;
            }
            0x2c => {
                let left = u16_at(d, pos + 1)? as usize;
                let top = u16_at(d, pos + 3)? as usize;
                let fw = u16_at(d, pos + 5)? as usize;
                let fh = u16_at(d, pos + 7)? as usize;
                let f = *d.get(pos + 9)?;
                pos += 10;
                let local = if f & 0x80 != 0 {
                    Some(read_table(d, &mut pos, f & 7)?)
                } else {
                    None
                };
                let interlaced = f & 0x40 != 0;
                let table = local.as_ref().or(global_palette.as_ref())?;
                let (values, used) = crate::lzw::decode(d.get(pos..)?, fw * fh)?;
                pos += used;
                if values.len() < fw * fh {
                    return None;
                }
                let before = canvas.clone();
                let rows: Vec<usize> = if interlaced {
                    let mut r = Vec::new();
                    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
                        r.extend((start..fh).step_by(step));
                    }
                    r
                } else {
                    (0..fh).collect()
                };
                for (k, &y) in rows.iter().enumerate() {
                    for x in 0..fw {
                        let v = values[k * fw + x];
                        if Some(v) == transparent {
                            continue;
                        }
                        let (cx, cy) = (left + x, top + y);
                        if cx >= width || cy >= height {
                            continue;
                        }
                        let c = table.get(v as usize).copied().unwrap_or([0; 3]);
                        let i = (cy * width + cx) * 4;
                        canvas[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                    }
                }
                frames.push(DecodedFrame {
                    rgba: canvas.clone(),
                    delay_cs: delay,
                    disposal,
                    rect: [left as u16, top as u16, fw as u16, fh as u16],
                    has_local_palette: local.is_some(),
                    transparent,
                });
                match disposal {
                    2 => {
                        for y in top..(top + fh).min(height) {
                            for x in left..(left + fw).min(width) {
                                let i = (y * width + x) * 4;
                                canvas[i..i + 4].copy_from_slice(&[0; 4]);
                            }
                        }
                    }
                    3 => canvas = before,
                    _ => {}
                }
                delay = 0;
                disposal = 0;
                transparent = None;
            }
            _ => return None,
        }
    }
    Some(Decoded {
        width,
        height,
        repeat,
        global_palette,
        frames,
    })
}

/// Peak signal-to-noise ratio over the RGB channels of opaque pixels, in
/// dB (100 for identical images).
pub fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let mut se = 0.0f64;
    let mut n = 0.0f64;
    for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        for c in 0..3 {
            let d = p[c] as f64 - q[c] as f64;
            se += d * d;
        }
        n += 3.0;
    }
    if se == 0.0 {
        return 100.0;
    }
    10.0 * std::primitive::f64::log10(255.0 * 255.0 / (se / n))
}

fn srgb_to_lab(c: [u8; 3]) -> [f64; 3] {
    let lin = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (lin(c[0]), lin(c[1]), lin(c[2]));
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.119192 * g + 0.9503041 * b) / 1.08883;
    let f = |t: f64| {
        if t > 216.0 / 24389.0 {
            t.cbrt()
        } else {
            (24389.0 / 27.0 * t + 16.0) / 116.0
        }
    };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIEDE2000 colour difference between two sRGB colours.
pub fn delta_e2000(c1: [u8; 3], c2: [u8; 3]) -> f64 {
    use core::f64::consts::PI;
    let [l1, a1, b1] = srgb_to_lab(c1);
    let [l2, a2, b2] = srgb_to_lab(c2);
    let c1s = (a1 * a1 + b1 * b1).sqrt();
    let c2s = (a2 * a2 + b2 * b2).sqrt();
    let cm = (c1s + c2s) / 2.0;
    let g = 0.5 * (1.0 - (cm.powi(7) / (cm.powi(7) + 25f64.powi(7))).sqrt());
    let a1p = (1.0 + g) * a1;
    let a2p = (1.0 + g) * a2;
    let c1p = (a1p * a1p + b1 * b1).sqrt();
    let c2p = (a2p * a2p + b2 * b2).sqrt();
    let h = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            let v = b.atan2(a).to_degrees();
            if v < 0.0 { v + 360.0 } else { v }
        }
    };
    let h1p = h(b1, a1p);
    let h2p = h(b2, a2p);
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dhp = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let dh = 2.0 * (c1p * c2p).sqrt() * (dhp.to_radians() / 2.0).sin();
    let lm = (l1 + l2) / 2.0;
    let cmp = (c1p + c2p) / 2.0;
    let hm = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * ((hm - 30.0) * PI / 180.0).cos()
        + 0.24 * ((2.0 * hm) * PI / 180.0).cos()
        + 0.32 * ((3.0 * hm + 6.0) * PI / 180.0).cos()
        - 0.20 * ((4.0 * hm - 63.0) * PI / 180.0).cos();
    let d_theta = 30.0 * (-((hm - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cmp.powi(7) / (cmp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lm - 50.0).powi(2) / (20.0 + (lm - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cmp;
    let sh = 1.0 + 0.015 * cmp * t;
    let rt = -(2.0 * d_theta * PI / 180.0).sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dh / sh).powi(2) + rt * (dc / sc) * (dh / sh)).sqrt()
}

/// Mean CIEDE2000 over the pixels of two RGBA images, comparing each pixel
/// against a 3x3 box-blurred version of both (what the eye sees from a
/// normal distance: dither averages out), and the plain per-pixel mean.
/// Returns `(blurred, per_pixel)`.
pub fn mean_delta_e(a: &[u8], b: &[u8], width: usize, height: usize) -> (f64, f64) {
    let blur = |img: &[u8]| -> Vec<[u8; 3]> {
        let mut out = vec![[0u8; 3]; width * height];
        for y in 0..height {
            for x in 0..width {
                let mut s = [0u32; 3];
                let mut n = 0;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                        if xx < 0 || yy < 0 || xx >= width as i32 || yy >= height as i32 {
                            continue;
                        }
                        let i = (yy as usize * width + xx as usize) * 4;
                        for c in 0..3 {
                            s[c] += img[i + c] as u32;
                        }
                        n += 1;
                    }
                }
                out[y * width + x] = [
                    ((s[0] + n / 2) / n) as u8,
                    ((s[1] + n / 2) / n) as u8,
                    ((s[2] + n / 2) / n) as u8,
                ];
            }
        }
        out
    };
    let (ba, bb) = (blur(a), blur(b));
    let mut blurred = 0.0;
    let mut plain = 0.0;
    let mut cache = std::collections::HashMap::new();
    for i in 0..width * height {
        let p = [a[i * 4], a[i * 4 + 1], a[i * 4 + 2]];
        let q = [b[i * 4], b[i * 4 + 1], b[i * 4 + 2]];
        plain += *cache.entry((p, q)).or_insert_with(|| delta_e2000(p, q));
        blurred += *cache
            .entry((ba[i], bb[i]))
            .or_insert_with(|| delta_e2000(ba[i], bb[i]));
    }
    let n = (width * height) as f64;
    (blurred / n, plain / n)
}

/// Synthetic RGBA frames of `width` x `height`: a moving gradient, a
/// rotating set of saturated discs, a moving text-like stripe pattern and
/// noise, `frames` of them. Deterministic.
pub fn synthetic_clip(width: usize, height: usize, frames: usize) -> Vec<Vec<u8>> {
    let mut seed = 0x1234_5678u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 24) as i32 - 128
    };
    (0..frames)
        .map(|t| {
            let mut px = vec![0u8; width * height * 4];
            let tf = t as f32;
            for y in 0..height {
                for x in 0..width {
                    let i = (y * width + x) * 4;
                    let u = x as f32 / width as f32;
                    let v = y as f32 / height as f32;
                    // A sky-like gradient that drifts.
                    let mut c = [
                        40.0 + 180.0 * v,
                        90.0 + 100.0 * u,
                        200.0 - 120.0 * v + 10.0 * (tf * 0.1).sin(),
                    ];
                    // Moving discs.
                    for k in 0..4 {
                        let a = tf * 0.08 + k as f32 * 1.57;
                        let (cx, cy) = (0.5 + 0.3 * a.cos(), 0.5 + 0.3 * a.sin());
                        let d = ((u - cx) * (u - cx) * 4.0 + (v - cy) * (v - cy)).sqrt();
                        if d < 0.15 {
                            let shade = 1.0 - d / 0.15;
                            let base = [
                                [230.0, 40.0, 40.0],
                                [40.0, 200.0, 60.0],
                                [250.0, 220.0, 30.0],
                                [120.0, 40.0, 210.0],
                            ][k];
                            for ch in 0..3 {
                                c[ch] = base[ch] * (0.4 + 0.6 * shade);
                            }
                        }
                    }
                    // A static text-like block.
                    if (0.05..0.35).contains(&u)
                        && (0.75..0.9).contains(&v)
                        && ((x / 2 + y / 3) % 5 < 2)
                    {
                        c = [20.0, 20.0, 20.0];
                    }
                    let nz = noise() as f32 * 0.03;
                    for ch in 0..3 {
                        px[i + ch] = (c[ch] + nz).clamp(0.0, 255.0) as u8;
                    }
                    px[i + 3] = 255;
                }
            }
            px
        })
        .collect()
}
