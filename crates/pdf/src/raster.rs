//! Image samples: decoding an image XObject or inline image into one
//! byte per sample, changing pixels, resampling, and encoding back as
//! Flate (with PNG predictors chosen per row) or JPEG.
//!
//! Decoding covers every filter chain Sublime's decoders read (Flate,
//! LZW, ASCIIHex, ASCII85, RunLength, with predictors) and JPEG through
//! Sublime's reader (grey and YCbCr/RGB); JPEG 2000, JBIG2, CCITT fax and
//! four-component JPEGs are refused, and callers leave such images be.

use sublime::image::{ColorType, Image};
use sublime::io::deflate::Level;
use sublime::io::deflate::compress::deflate_with;

use crate::cos::{Dictionary, Object, dict_remove, dict_set, name, number};
use crate::doc::Document;

/// An image's samples, one byte each (values below 2^bpc for bpc < 8;
/// 16-bit samples keep their high byte).
#[derive(Debug, Clone)]
pub struct Raster {
    pub width: usize,
    pub height: usize,
    /// Samples per pixel as stored (1 for Indexed and masks).
    pub comps: usize,
    /// Bits per sample of the values (1, 2, 4 or 8).
    pub bpc: u8,
    pub samples: Vec<u8>,
    /// Decoded from a JPEG (samples are grey or RGB, 8 bits).
    pub from_jpeg: bool,
    /// The colour space's kind.
    pub space: Space,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Space {
    Gray,
    Rgb,
    Cmyk,
    Lab,
    /// Indexed: the base's component count and the palette.
    Indexed {
        base: usize,
        hival: usize,
        palette: Vec<u8>,
    },
    /// Separation, DeviceN and others: n components.
    Other(usize),
    /// A stencil mask (ImageMask true).
    Mask,
}

impl Space {
    pub fn comps(&self) -> usize {
        match self {
            Space::Gray | Space::Mask | Space::Indexed { .. } => 1,
            Space::Rgb | Space::Lab => 3,
            Space::Cmyk => 4,
            Space::Other(n) => *n,
        }
    }
}

/// Why an image cannot be read.
pub type Why = String;

/// The colour space of an image dictionary.
pub fn space_of(doc: &mut Document, d: &Dictionary) -> Result<Space, Why> {
    if matches!(d.get(b"ImageMask"), Some(Object::Bool(true))) {
        return Ok(Space::Mask);
    }
    let cs = match d.get(b"ColorSpace") {
        Some(o) => doc.resolve(o),
        None => return Err("no colour space".into()),
    };
    space_from(doc, &cs, 0)
}

fn space_from(doc: &mut Document, cs: &Object, depth: u32) -> Result<Space, Why> {
    if depth > 4 {
        return Err("colour space loop".into());
    }
    match cs {
        Object::Name(n) => Ok(match n.as_slice() {
            b"DeviceGray" | b"G" | b"CalGray" => Space::Gray,
            b"DeviceRGB" | b"RGB" | b"CalRGB" => Space::Rgb,
            b"DeviceCMYK" | b"CMYK" => Space::Cmyk,
            other => return Err(format!("colour space {}", String::from_utf8_lossy(other))),
        }),
        Object::Array(items) => {
            let kind = items.first().and_then(Object::as_name).unwrap_or(b"");
            match kind {
                b"CalGray" => Ok(Space::Gray),
                b"CalRGB" => Ok(Space::Rgb),
                b"Lab" => Ok(Space::Lab),
                b"ICCBased" => {
                    let n = match items.get(1) {
                        Some(Object::Reference(r, _)) => doc
                            .dict(*r)
                            .and_then(|d| d.get(b"N"))
                            .and_then(Object::as_integer)
                            .unwrap_or(3),
                        _ => 3,
                    };
                    Ok(match n {
                        1 => Space::Gray,
                        4 => Space::Cmyk,
                        _ => Space::Rgb,
                    })
                }
                b"Indexed" | b"I" => {
                    let base = items.get(1).map(|o| doc.resolve(o)).unwrap_or(Object::Null);
                    let base = space_from(doc, &base, depth + 1)?.comps();
                    let hival = items
                        .get(2)
                        .and_then(Object::as_integer)
                        .unwrap_or(255)
                        .clamp(0, 255) as usize;
                    let palette = match items.get(3) {
                        Some(Object::String(s)) => s.clone(),
                        Some(Object::Reference(r, _)) => doc
                            .stream(*r)
                            .and_then(|s| s.decoded().ok())
                            .unwrap_or_default(),
                        _ => Vec::new(),
                    };
                    Ok(Space::Indexed {
                        base,
                        hival,
                        palette,
                    })
                }
                b"Separation" => Ok(Space::Other(1)),
                b"DeviceN" => Ok(Space::Other(
                    items
                        .get(1)
                        .and_then(Object::as_array)
                        .map_or(1, <[Object]>::len),
                )),
                _ => match items.first() {
                    Some(first @ Object::Name(_)) if items.len() == 1 => {
                        space_from(doc, first, depth + 1)
                    }
                    _ => Err("colour space".into()),
                },
            }
        }
        _ => Err("colour space".into()),
    }
}

fn filter_names(d: &Dictionary) -> Vec<Vec<u8>> {
    match d.get(b"Filter") {
        Some(Object::Name(n)) => vec![n.clone()],
        Some(Object::Array(items)) => items
            .iter()
            .filter_map(|i| i.as_name().map(<[u8]>::to_vec))
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the image's data is a JPEG (its last filter is DCT).
pub fn is_jpeg(d: &Dictionary) -> bool {
    filter_names(d)
        .last()
        .is_some_and(|f| f == b"DCTDecode" || f == b"DCT")
}

/// Removes Exif segments from a JPEG: PDF viewers ignore its orientation,
/// and Sublime's reader would apply it.
fn without_exif(jpeg: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let mut at = 2;
    let mut out: Option<Vec<u8>> = None;
    let mut copied = 0;
    while at + 4 <= jpeg.len() && jpeg[at] == 0xFF {
        let marker = jpeg[at + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if marker == 0xFF || marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            at += if marker == 0xFF { 1 } else { 2 };
            continue;
        }
        let length = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        if marker == 0xE1 {
            let o = out.get_or_insert_with(Vec::new);
            o.extend_from_slice(&jpeg[copied..at]);
            copied = (at + 2 + length).min(jpeg.len());
        }
        at += 2 + length;
    }
    match out {
        Some(mut o) => {
            o.extend_from_slice(&jpeg[copied.min(jpeg.len())..]);
            std::borrow::Cow::Owned(o)
        }
        None => std::borrow::Cow::Borrowed(jpeg),
    }
}

/// Decodes an image from its (already expanded) dictionary and raw
/// stream bytes (decrypted, still filtered).
pub fn decode(doc: &mut Document, d: &Dictionary, raw: &[u8]) -> Result<Raster, Why> {
    let int = |k: &[u8]| d.get(k).and_then(Object::as_integer).unwrap_or(0);
    let width = int(b"Width").max(0) as usize;
    let height = int(b"Height").max(0) as usize;
    if width == 0 || height == 0 || width.saturating_mul(height) > 120_000_000 {
        return Err("image size".into());
    }
    for f in filter_names(d) {
        if matches!(
            f.as_slice(),
            b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode" | b"CCF" | b"Crypt"
        ) {
            return Err(format!("{} images", String::from_utf8_lossy(&f)));
        }
    }
    let space = space_of(doc, d)?;
    let data = if d.get(b"Filter").is_some() {
        crate::cos::decode(d, raw)?
    } else {
        raw.to_vec()
    };
    if is_jpeg(d) {
        if !matches!(space, Space::Gray | Space::Rgb) {
            return Err("CMYK JPEG images".into());
        }
        let (image, _) =
            sublime::io::jpeg::reader::read_jpeg(&without_exif(&data)).map_err(|e| e.0)?;
        if image.width as usize != width || image.height as usize != height {
            return Err("JPEG size differs from the image's".into());
        }
        let (comps, space) = match image.color {
            ColorType::Gray => (1, Space::Gray),
            _ => (3, Space::Rgb),
        };
        let samples = match image.color {
            ColorType::Gray | ColorType::Rgb => image.pixels,
            ColorType::GrayAlpha => image.pixels.chunks_exact(2).map(|p| p[0]).collect(),
            ColorType::Rgba => image
                .pixels
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect(),
        };
        return Ok(Raster {
            width,
            height,
            comps,
            bpc: 8,
            samples,
            from_jpeg: true,
            space,
        });
    }
    let bpc = if space == Space::Mask {
        1
    } else {
        int(b"BitsPerComponent")
    };
    if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
        return Err("bits per component".into());
    }
    let comps = space.comps();
    let row = (width * comps * bpc as usize).div_ceil(8);
    let mut samples = Vec::with_capacity(width * height * comps);
    for y in 0..height {
        let start = y * row;
        let line = data.get(start..start + row);
        let line = match line {
            Some(l) => std::borrow::Cow::Borrowed(l),
            // Short data: the rest reads as zero, as viewers draw it.
            None => {
                let mut l = data.get(start.min(data.len())..).unwrap_or(&[]).to_vec();
                l.resize(row, 0);
                std::borrow::Cow::Owned(l)
            }
        };
        unpack(&line, width * comps, bpc as u8, &mut samples);
    }
    Ok(Raster {
        width,
        height,
        comps,
        bpc: if bpc == 16 { 8 } else { bpc as u8 },
        samples,
        from_jpeg: false,
        space,
    })
}

fn unpack(line: &[u8], count: usize, bpc: u8, out: &mut Vec<u8>) {
    match bpc {
        8 => out.extend_from_slice(&line[..count]),
        16 => out.extend(line.chunks_exact(2).take(count).map(|p| p[0])),
        _ => {
            let per = 8 / bpc as usize;
            let mask = (1u16 << bpc) as u8 - 1;
            for i in 0..count {
                let byte = line[i / per];
                let shift = 8 - bpc as usize * (i % per + 1);
                out.push((byte >> shift) & mask);
            }
        }
    }
}

fn pack(samples: &[u8], width_samples: usize, bpc: u8) -> Vec<u8> {
    if bpc == 8 {
        return samples.to_vec();
    }
    let per = 8 / bpc as usize;
    let row = width_samples.div_ceil(per);
    let rows = samples.len() / width_samples.max(1);
    let mut out = vec![0u8; row * rows];
    for y in 0..rows {
        for x in 0..width_samples {
            let v = samples[y * width_samples + x];
            let shift = 8 - bpc as usize * (x % per + 1);
            out[y * row + x / per] |= v << shift;
        }
    }
    out
}

/// The sample values that paint black (or, for a mask, nothing), given
/// the image's /Decode array.
pub fn black(r: &Raster, decode: Option<&[f64]>) -> Vec<u8> {
    let max = ((1u32 << r.bpc) - 1) as f64;
    let want: Vec<f64> = match &r.space {
        Space::Mask => {
            // Sample 1 is unpainted with the default Decode [0 1].
            let inverted = decode.is_some_and(|d| d.len() >= 2 && d[0] > d[1]);
            return vec![if inverted { 0 } else { 1 }];
        }
        Space::Indexed {
            base,
            hival,
            palette,
        } => {
            // The darkest palette entry.
            let mut best = (f64::NEG_INFINITY, 0usize);
            for i in 0..=*hival {
                let Some(e) = palette.get(i * base..(i + 1) * base) else {
                    break;
                };
                let e: Vec<f64> = e.iter().map(|&v| f64::from(v)).collect();
                let darkness = match base {
                    1 => 255.0 - e[0],
                    3 => 255.0 - (0.3 * e[0] + 0.59 * e[1] + 0.11 * e[2]),
                    4 => e[0] + e[1] + e[2] + 2.0 * e[3],
                    _ => 0.0,
                };
                if darkness > best.0 {
                    best = (darkness, i);
                }
            }
            return vec![best.1.min(max as usize) as u8];
        }
        Space::Gray | Space::Rgb => vec![0.0; r.comps],
        Space::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
        Space::Lab => vec![0.0, 0.0, 0.0],
        Space::Other(n) => vec![1.0; *n],
    };
    let ranges: Vec<(f64, f64)> = (0..r.comps)
        .map(|k| match decode {
            Some(d) if d.len() >= 2 * (k + 1) => (d[2 * k], d[2 * k + 1]),
            _ => match (&r.space, k) {
                (Space::Lab, 0) => (0.0, 100.0),
                (Space::Lab, _) => (-100.0, 100.0),
                _ => (0.0, 1.0),
            },
        })
        .collect();
    want.iter()
        .zip(&ranges)
        .map(|(c, (lo, hi))| {
            let t = if (hi - lo).abs() < 1e-12 {
                0.0
            } else {
                (c - lo) / (hi - lo)
            };
            (t.clamp(0.0, 1.0) * max).round() as u8
        })
        .collect()
}

impl Raster {
    /// Sets the pixels in columns x0..x1 and rows y0..y1 to `value`.
    pub fn fill(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, value: &[u8]) {
        let (x1, y1) = (x1.min(self.width), y1.min(self.height));
        for y in y0..y1 {
            for x in x0..x1 {
                let at = (y * self.width + x) * self.comps;
                for (k, v) in value.iter().enumerate().take(self.comps) {
                    self.samples[at + k] = *v;
                }
            }
        }
    }

    /// Distinct colours, up to `limit` (then `limit`): few means a chart
    /// or screenshot JPEG would smear.
    pub fn colours(&self, limit: usize) -> usize {
        let mut seen = std::collections::HashSet::new();
        let step = (self.width * self.height / 65_536).max(1);
        for px in self.samples.chunks_exact(self.comps).step_by(step) {
            let key = px.iter().fold(0u32, |a, &b| a << 8 | u32::from(b));
            seen.insert(key);
            if seen.len() >= limit {
                return limit;
            }
        }
        seen.len()
    }

    /// Resampled to `width` by `height` with a Mitchell–Netravali cubic
    /// (B = C = 1/3) widened by the scale, so downsampling averages
    /// without the ringing of Lanczos or the blur of a box. Only for
    /// 8-bit continuous-tone samples.
    pub fn resample(&self, width: usize, height: usize) -> Raster {
        let horizontal = weights(self.width, width);
        let vertical = weights(self.height, height);
        let c = self.comps;
        // Horizontal pass, rows kept as 16-bit fixed point.
        let mut wide = vec![0u16; width * self.height * c];
        for y in 0..self.height {
            let src = &self.samples[y * self.width * c..(y + 1) * self.width * c];
            let dst = &mut wide[y * width * c..(y + 1) * width * c];
            for (x, (start, ws)) in horizontal.iter().enumerate() {
                for k in 0..c {
                    let mut acc = 0.0f32;
                    for (i, w) in ws.iter().enumerate() {
                        acc += f32::from(src[(start + i) * c + k]) * w;
                    }
                    dst[x * c + k] = (acc * 256.0).clamp(0.0, 65535.0) as u16;
                }
            }
        }
        let mut samples = vec![0u8; width * height * c];
        let stride = width * c;
        for (y, (start, ws)) in vertical.iter().enumerate() {
            let dst = &mut samples[y * stride..(y + 1) * stride];
            for (x, d) in dst.iter_mut().enumerate() {
                let mut acc = 0.0f32;
                for (i, w) in ws.iter().enumerate() {
                    acc += f32::from(wide[(start + i) * stride + x]) * w;
                }
                *d = (acc / 256.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        Raster {
            width,
            height,
            samples,
            ..self.clone_shape()
        }
    }

    fn clone_shape(&self) -> Raster {
        Raster {
            width: 0,
            height: 0,
            comps: self.comps,
            bpc: self.bpc,
            samples: Vec::new(),
            from_jpeg: self.from_jpeg,
            space: self.space.clone(),
        }
    }
}

fn mitchell(x: f32) -> f32 {
    let x = x.abs();
    let (b, c) = (1.0 / 3.0, 1.0 / 3.0);
    if x < 1.0 {
        ((12.0 - 9.0 * b - 6.0 * c) * x * x * x
            + (-18.0 + 12.0 * b + 6.0 * c) * x * x
            + (6.0 - 2.0 * b))
            / 6.0
    } else if x < 2.0 {
        ((-b - 6.0 * c) * x * x * x
            + (6.0 * b + 30.0 * c) * x * x
            + (-12.0 * b - 48.0 * c) * x
            + (8.0 * b + 24.0 * c))
            / 6.0
    } else {
        0.0
    }
}

/// For each target index: the first source index and the weights.
fn weights(source: usize, target: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = source as f32 / target as f32;
    let widen = scale.max(1.0);
    let support = 2.0 * widen;
    (0..target)
        .map(|t| {
            let center = (t as f32 + 0.5) * scale;
            let lo = ((center - support).floor().max(0.0)) as usize;
            let hi = ((center + support).ceil() as usize).min(source);
            let mut ws: Vec<f32> = (lo..hi)
                .map(|s| mitchell((s as f32 + 0.5 - center) / widen))
                .collect();
            let sum: f32 = ws.iter().sum();
            if sum.abs() > 1e-6 {
                ws.iter_mut().for_each(|w| *w /= sum);
            }
            (lo, ws)
        })
        .collect()
}

/// zlib data of `rows` (each `row` bytes, `bpp` bytes a pixel) with a
/// PNG predictor chosen per row by the smallest sum of absolute values
/// (libpng's heuristic). Returns the data and whether predictors were
/// used (they are not for images under 3 rows or 1-bit data).
pub fn flate_rows(data: &[u8], row: usize, bpp: usize, effort: Level) -> (Vec<u8>, bool) {
    let rows = data.len().checked_div(row).unwrap_or(0);
    let zlib = |bytes: &[u8]| {
        let mut out = Vec::with_capacity(bytes.len() / 3 + 64);
        out.extend_from_slice(&[0x78, 0xDA]);
        deflate_with(bytes, &mut out, effort);
        out.extend_from_slice(&sublime::io::png::adler32(bytes).to_be_bytes());
        out
    };
    if rows < 3 || row == 0 {
        return (zlib(data), false);
    }
    let mut filtered = Vec::with_capacity(data.len() + rows);
    let zero = vec![0u8; row];
    let mut candidate = vec![0u8; row];
    let mut best = vec![0u8; row];
    for y in 0..rows {
        let cur = &data[y * row..(y + 1) * row];
        let prev = if y == 0 {
            &zero[..]
        } else {
            &data[(y - 1) * row..y * row]
        };
        let mut best_score = u64::MAX;
        let mut best_type = 0u8;
        for t in 0..5u8 {
            for i in 0..row {
                let a = if i >= bpp { cur[i - bpp] } else { 0 };
                let b = prev[i];
                let c = if i >= bpp { prev[i - bpp] } else { 0 };
                let p = match t {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                    _ => paeth(a, b, c),
                };
                candidate[i] = cur[i].wrapping_sub(p);
            }
            let score: u64 = candidate
                .iter()
                .map(|&v| u64::from((v as i8).unsigned_abs()))
                .sum();
            if score < best_score {
                best_score = score;
                best_type = t;
                best.copy_from_slice(&candidate);
            }
        }
        filtered.push(best_type);
        filtered.extend_from_slice(&best);
    }
    (zlib(&filtered), true)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// The raster as Flate data, with the dictionary entries that describe
/// it set on `d` (Filter, DecodeParms, BitsPerComponent, Width, Height;
/// a JPEG's colour space becomes the decoded one).
pub fn encode_flate(r: &Raster, d: &mut Dictionary, effort: Level) -> Vec<u8> {
    let width_samples = r.width * r.comps;
    let packed = pack(&r.samples, width_samples, r.bpc);
    let row = (width_samples * r.bpc as usize).div_ceil(8);
    let bpp = (r.comps * r.bpc as usize).div_ceil(8).max(1);
    let (data, predicted) = if r.bpc == 8 {
        flate_rows(&packed, row, bpp, effort)
    } else {
        flate_rows(&packed, row, 1, effort)
    };
    // The predicted form wins only when smaller; try the plain one for
    // small or noisy images.
    let (data, predicted) = if predicted && data.len() > 4096 {
        (data, true)
    } else {
        let plain = flate_rows(&packed, 0, 1, effort).0;
        if predicted && data.len() < plain.len() {
            (data, true)
        } else {
            (plain, false)
        }
    };
    dict_set(d, b"Filter", name(b"FlateDecode"));
    if predicted {
        dict_set(
            d,
            b"DecodeParms",
            Object::Dictionary(crate::cos::dict(vec![
                (b"Predictor", Object::Integer(15)),
                (b"Colors", Object::Integer(r.comps as i64)),
                (b"BitsPerComponent", Object::Integer(i64::from(r.bpc))),
                (b"Columns", Object::Integer(r.width as i64)),
            ])),
        );
    } else {
        dict_remove(d, b"DecodeParms");
    }
    set_shape(r, d);
    data
}

fn set_shape(r: &Raster, d: &mut Dictionary) {
    dict_set(d, b"Width", number(r.width as f64));
    dict_set(d, b"Height", number(r.height as f64));
    if r.space != Space::Mask {
        dict_set(d, b"BitsPerComponent", Object::Integer(i64::from(r.bpc)));
    }
    dict_remove(d, b"Length");
}

/// The raster as a JPEG at `quality` (1 to 100), for 8-bit grey or RGB.
pub fn encode_jpeg(r: &Raster, d: &mut Dictionary, quality: u8) -> Option<Vec<u8>> {
    if r.bpc != 8 || !matches!(r.comps, 1 | 3) || !matches!(r.space, Space::Gray | Space::Rgb) {
        return None;
    }
    let image = Image {
        width: r.width as u32,
        height: r.height as u32,
        color: if r.comps == 1 {
            ColorType::Gray
        } else {
            ColorType::Rgb
        },
        pixels: r.samples.clone(),
    };
    let mut out = Vec::new();
    sublime::io::jpeg::writer::write_jpeg(&image, &mut out, quality).ok()?;
    dict_set(d, b"Filter", name(b"DCTDecode"));
    dict_remove(d, b"DecodeParms");
    set_shape(r, d);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trip() {
        let samples = vec![1, 0, 1, 1, 0, 0, 0, 1, 1, 1];
        let packed = pack(&samples, 5, 1);
        let mut back = Vec::new();
        unpack(&packed[..1], 5, 1, &mut back);
        unpack(&packed[1..], 5, 1, &mut back);
        assert_eq!(back, samples);
    }

    #[test]
    fn resample_keeps_flat_areas_flat() {
        let r = Raster {
            width: 40,
            height: 30,
            comps: 3,
            bpc: 8,
            samples: vec![200; 40 * 30 * 3],
            from_jpeg: false,
            space: Space::Rgb,
        };
        let small = r.resample(13, 10);
        assert_eq!(small.samples.len(), 13 * 10 * 3);
        assert!(small.samples.iter().all(|&v| v == 200));
    }

    #[test]
    fn predictors_round_trip_through_sublime() {
        let w = 37;
        let data: Vec<u8> = (0..w * 3 * 20).map(|i| (i * 7 % 251) as u8).collect();
        let r = Raster {
            width: w,
            height: 20,
            comps: 3,
            bpc: 8,
            samples: data.clone(),
            from_jpeg: false,
            space: Space::Rgb,
        };
        let mut d = Dictionary::default();
        let bytes = encode_flate(&r, &mut d, Level::Default);
        let back = crate::cos::decode(&d, &bytes).unwrap();
        assert_eq!(back, data);
    }
}
