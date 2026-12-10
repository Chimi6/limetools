//! PNG, APNG and GIF: encode, decode with our decoders, and compare pixels
//! exactly; the APNG specification's disposal and blending behaviours on
//! hand-made files; every PNG colour type, depth and interlacing; GIF
//! features (interlace, local palettes, disposal, loop count, comments);
//! and hostile input (truncation, corruption, absurd sizes) that must
//! never panic.

use imagefx::decode::{DecodeError, Decoder, Kind};
use imagefx::deflate::zlib_compress;
use imagefx::gif::{GifEncoder, GifOptions};
use imagefx::png::{PngEncoder, PngOptions, PngPalette};
use imagefx::testkit::decode_gif;
use imagefx::{CLEAR, KEEP};

const LIMIT: usize = 1 << 26;

fn rnd(seed: &mut u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed
}

/// Every frame of a file, composited, with its delay.
fn decode_all(bytes: &[u8]) -> (usize, usize, i32, Vec<(Vec<u8>, u32)>) {
    let mut d = Decoder::open(bytes, LIMIT).expect("opens");
    let mut frames = Vec::new();
    while let Some(k) = d.next_frame() {
        frames.push((d.canvas().to_vec(), d.meta(k).unwrap().delay_ms));
    }
    (d.width(), d.height(), d.repeat(), frames)
}

/// The picture at every millisecond step of the frames' delays (a frame
/// that merged into the previous one's delay shows the same).
fn timeline(frames: &[(Vec<u8>, u32)], step: u32) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (f, d) in frames {
        for _ in 0..(d / step).max(1) {
            out.push(f.clone());
        }
    }
    out
}

/// A pixel-art walk cycle: background, a sprite, transparent margins
/// that change, a colour-cycled stripe, sometimes a translucent shadow.
fn sprite(w: usize, h: usize, n: usize, translucent: bool) -> Vec<Vec<u8>> {
    let pal: [[u8; 4]; 6] = [
        [0, 0, 0, 0],
        [24, 20, 37, 255],
        [229, 59, 68, 255],
        [254, 174, 52, 255],
        [99, 199, 77, 255],
        [44, 232, 245, 255],
    ];
    (0..n)
        .map(|t| {
            let mut f = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let mut c = if y >= h - 3 {
                        pal[1 + (x / 2 + t) % 4]
                    } else {
                        pal[0]
                    };
                    let sx = (t * 2) % w;
                    if x >= sx && x < sx + 5 && y >= h / 3 && y < h / 3 + 6 {
                        c = pal[2 + (x + y) % 2];
                    }
                    if translucent && y == h - 4 && x >= sx && x < sx + 5 {
                        c = [0, 0, 0, 96];
                    }
                    if t % 3 == 1 && x < 3 && y < 3 {
                        c = pal[5];
                    }
                    f[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&c);
                }
            }
            f
        })
        .collect()
}

fn encode_apng(
    frames: &[Vec<u8>],
    w: usize,
    h: usize,
    delays: &[u32],
    options: PngOptions,
) -> Vec<u8> {
    let mut e = PngEncoder::new(PngOptions {
        width: w as u32,
        height: h as u32,
        ..options
    });
    for (f, &d) in frames.iter().zip(delays) {
        e.push(f, d);
    }
    e.finish()
}

#[test]
fn png_round_trips_exactly_in_every_form() {
    let mut seed = 9u32;
    let mut cases: Vec<(usize, usize, Vec<u8>, u8)> = Vec::new();
    // (width, height, pixels, expected colour type)
    for &(w, h) in &[(1, 1), (3, 2), (7, 5), (17, 9), (64, 33)] {
        let n = w * h;
        for colors in [2usize, 4, 16, 200] {
            let pal: Vec<[u8; 4]> = (0..colors)
                .map(|i| {
                    if i == 0 {
                        [0, 0, 0, 0]
                    } else {
                        [
                            (rnd(&mut seed) | 1) as u8,
                            rnd(&mut seed) as u8,
                            rnd(&mut seed) as u8,
                            255,
                        ]
                    }
                })
                .collect();
            let px: Vec<u8> = (0..n)
                .flat_map(|_| pal[rnd(&mut seed) as usize % colors])
                .collect();
            cases.push((w, h, px, 3));
        }
        // Opaque, many colours: RGB.
        let px: Vec<u8> = (0..n)
            .flat_map(|i| [i as u8, (i * 7) as u8, (rnd(&mut seed) | 1) as u8, 255])
            .collect();
        cases.push((w, h, px, if n > 256 { 2 } else { 3 }));
        // Grey, many levels: grey.
        let px: Vec<u8> = (0..n)
            .flat_map(|i| [(i % 251) as u8; 3].into_iter().chain([255]))
            .collect();
        cases.push((w, h, px, if n > 16 { 0 } else { 3 }));
        // Translucent, many colours: RGBA.
        let px: Vec<u8> = (0..n)
            .flat_map(|_| (rnd(&mut seed)).to_le_bytes())
            .collect();
        cases.push((w, h, px, if n > 256 { 6 } else { 3 }));
        // Binary alpha, one transparent colour, many opaque: RGB + key.
        let px: Vec<u8> = (0..n)
            .flat_map(|i| {
                if i % 3 == 0 {
                    [9, 9, 9, 0]
                } else {
                    [i as u8, (i >> 8) as u8 | 16, 200, 255]
                }
            })
            .collect();
        cases.push((w, h, px, if n > 256 { 2 } else { 3 }));
        // Transparent pixels with different colour bytes stay distinct.
        let px: Vec<u8> = (0..n)
            .flat_map(|i| [i as u8, (i >> 8) as u8, 2, 0])
            .collect();
        cases.push((w, h, px, if n > 256 { 6 } else { 3 }));
    }
    for (w, h, px, ct) in cases {
        for effort in [0u8, 1, 4, 6, 9] {
            let bytes = imagefx::encode_png(&px, w as u32, h as u32, effort);
            assert_eq!(bytes[25], ct, "{w}x{h} colour type");
            let (dw, dh, _, frames) = decode_all(&bytes);
            assert_eq!((dw, dh, frames.len()), (w, h, 1));
            assert!(
                frames[0].0 == px,
                "{w}x{h} type {ct} effort {effort}: pixels differ"
            );
        }
    }
}

#[test]
fn png_palette_follows_the_preferred_or_exact_order() {
    let (w, h) = (8usize, 4usize);
    let pal = [
        [0u8, 0, 0, 0],
        [10, 20, 30, 255],
        [200, 100, 50, 255],
        [1, 2, 3, 255],
    ];
    let px: Vec<u8> = (0..w * h).flat_map(|i| pal[[2, 1, 0][i % 3]]).collect();
    for (palette, want) in [
        (
            PngPalette::Prefer(pal.to_vec()),
            vec![pal[0], pal[1], pal[2]],
        ),
        (PngPalette::Exact(pal.to_vec()), pal.to_vec()),
    ] {
        let mut e = PngEncoder::new(PngOptions {
            width: w as u32,
            height: h as u32,
            palette,
            ..Default::default()
        });
        e.push(&px, 0);
        let bytes = e.finish();
        let d = imagefx::pngdec::PngDecoder::open(&bytes, LIMIT).unwrap();
        assert_eq!(d.palette, want);
        let (_, _, _, frames) = decode_all(&bytes);
        assert!(frames[0].0 == px);
    }
}

#[test]
fn apng_round_trips_every_frame_exactly() {
    let (w, h) = (24usize, 16usize);
    for translucent in [false, true] {
        let frames = sprite(w, h, 9, translucent);
        let delays: Vec<u32> = (0..9).map(|i| [100, 80, 120][i % 3]).collect();
        for effort in [1u8, 5, 9] {
            for optimize in [true, false] {
                for truecolor in [false, true] {
                    let bytes = encode_apng(
                        &frames,
                        w,
                        h,
                        &delays,
                        PngOptions {
                            effort,
                            optimize,
                            truecolor,
                            plays: 3,
                            ..Default::default()
                        },
                    );
                    let (dw, dh, repeat, got) = decode_all(&bytes);
                    assert_eq!((dw, dh, repeat), (w, h, 2));
                    let want: Vec<(Vec<u8>, u32)> =
                        frames.iter().cloned().zip(delays.iter().copied()).collect();
                    assert!(
                        timeline(&got, 20) == timeline(&want, 20),
                        "translucent {translucent} effort {effort} optimize {optimize} truecolor {truecolor}"
                    );
                }
            }
        }
    }
}

#[test]
fn apng_merges_still_frames_and_shrinks_with_differences() {
    let (w, h) = (48usize, 32usize);
    let mut frames = sprite(w, h, 6, false);
    frames.insert(2, frames[1].clone());
    let delays = vec![100; frames.len()];
    let opt = encode_apng(&frames, w, h, &delays, PngOptions::default());
    let full = encode_apng(
        &frames,
        w,
        h,
        &delays,
        PngOptions {
            optimize: false,
            ..Default::default()
        },
    );
    let (_, _, _, got) = decode_all(&opt);
    assert_eq!(got.len(), frames.len() - 1, "the repeated frame merged");
    assert_eq!(got[1].1, 200);
    assert!(opt.len() < full.len(), "{} vs {}", opt.len(), full.len());
}

#[test]
fn apng_opaque_animation_with_many_colours() {
    let (w, h) = (40usize, 30usize);
    let frames: Vec<Vec<u8>> = (0..5)
        .map(|t| {
            (0..w * h)
                .flat_map(|i| {
                    let (x, y) = (i % w, i / w);
                    let moving = x >= t * 5 && x < t * 5 + 6 && y > 10 && y < 18;
                    if moving {
                        [255, 0, 0, 255]
                    } else {
                        [x as u8 * 6, y as u8 * 8, (x * y) as u8, 255]
                    }
                })
                .collect()
        })
        .collect();
    let bytes = encode_apng(&frames, w, h, &[50; 5], PngOptions::default());
    assert_eq!(bytes[25], 2, "RGB with a tRNS key");
    let (_, _, _, got) = decode_all(&bytes);
    assert_eq!(got.len(), 5);
    for (g, f) in got.iter().zip(&frames) {
        assert!(g.0 == *f);
    }
}

#[test]
fn indexed_frames_and_one_frame() {
    let (w, h) = (5usize, 3usize);
    let palette = [[0u8, 0, 0, 0], [255, 255, 255, 255], [255, 0, 0, 128]];
    let mut e = PngEncoder::new(PngOptions {
        width: w as u32,
        height: h as u32,
        palette: PngPalette::Exact(palette.to_vec()),
        ..Default::default()
    });
    let idx: Vec<u8> = (0..w * h).map(|i| (i % 3) as u8).collect();
    e.push_indexed(&idx, &palette, 70);
    let bytes = e.finish();
    assert!(
        !bytes.windows(4).any(|c| c == b"acTL"),
        "one frame is a plain PNG"
    );
    let (_, _, repeat, got) = decode_all(&bytes);
    assert_eq!(repeat, -1);
    let want: Vec<u8> = idx.iter().flat_map(|&i| palette[i as usize]).collect();
    assert!(got[0].0 == want);
    // No frames: a transparent image.
    let bytes = PngEncoder::new(PngOptions {
        width: 3,
        height: 2,
        ..Default::default()
    })
    .finish();
    let (_, _, _, got) = decode_all(&bytes);
    assert!(got[0].0.iter().all(|&b| b == 0));
}

// ---- hand-made files ----

fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(ty);
    out.extend_from_slice(data);
    let mut c = hash::Crc32::new();
    c.update(ty);
    c.update(data);
    out.extend_from_slice(&c.finish());
}

fn ihdr(w: u32, h: u32, depth: u8, ct: u8, interlace: u8) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[depth, ct, 0, 0, interlace]);
    v
}

/// Raw RGBA rows (filter 0) of a `w`x`h` rectangle, zlib-compressed.
fn rgba_idat(px: &[[u8; 4]]) -> Vec<u8> {
    let mut raw = vec![0u8];
    for p in px {
        raw.extend_from_slice(p);
    }
    zlib_compress(&raw, 6)
}

fn solid(w: usize, h: usize, c: [u8; 4]) -> Vec<u8> {
    let row: Vec<u8> = std::iter::once(0)
        .chain(c.iter().copied().cycle().take(w * 4))
        .collect();
    zlib_compress(&row.repeat(h), 6)
}

#[allow(clippy::too_many_arguments)]
fn fctl(seq: u32, w: u32, h: u32, x: u32, y: u32, delay: u16, dispose: u8, blend: u8) -> Vec<u8> {
    let mut v = Vec::new();
    for n in [seq, w, h, x, y] {
        v.extend_from_slice(&n.to_be_bytes());
    }
    v.extend_from_slice(&delay.to_be_bytes());
    v.extend_from_slice(&1000u16.to_be_bytes());
    v.push(dispose);
    v.push(blend);
    v
}

fn fdat(seq: u32, data: &[u8]) -> Vec<u8> {
    let mut v = seq.to_be_bytes().to_vec();
    v.extend_from_slice(data);
    v
}

fn px_at(f: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    let o = (y * w + x) * 4;
    [f[o], f[o + 1], f[o + 2], f[o + 3]]
}

/// A 4x4 APNG: frame 0 red everywhere (dispose `d0`), frame 1 a 2x2 blue
/// square at (1, 1) (blend `b1`, dispose `d1`), frame 2 a 1x1 green pixel at
/// (0, 0) drawn over.
fn spec_apng(d0: u8, d1: u8, b1: u8, half_blue: bool) -> Vec<u8> {
    let mut o = imagefx::png::SIGNATURE.to_vec();
    chunk(&mut o, b"IHDR", &ihdr(4, 4, 8, 6, 0));
    chunk(&mut o, b"acTL", &[0, 0, 0, 3, 0, 0, 0, 0]);
    chunk(&mut o, b"fcTL", &fctl(0, 4, 4, 0, 0, 100, d0, 0));
    chunk(&mut o, b"IDAT", &solid(4, 4, [255, 0, 0, 255]));
    chunk(&mut o, b"fcTL", &fctl(1, 2, 2, 1, 1, 100, d1, b1));
    let blue = if half_blue {
        [0, 0, 255, 128]
    } else {
        [0, 0, 255, 255]
    };
    chunk(&mut o, b"fdAT", &fdat(2, &solid(2, 2, blue)));
    chunk(&mut o, b"fcTL", &fctl(3, 1, 1, 0, 0, 100, 0, 1));
    chunk(&mut o, b"fdAT", &fdat(4, &rgba_idat(&[[0, 255, 0, 255]])));
    chunk(&mut o, b"IEND", &[]);
    o
}

#[test]
fn apng_specification_behaviours() {
    const R: [u8; 4] = [255, 0, 0, 255];
    const B: [u8; 4] = [0, 0, 255, 255];
    const G: [u8; 4] = [0, 255, 0, 255];
    const T: [u8; 4] = [0, 0, 0, 0];
    // Dispose none everywhere: blue stays, green added.
    let (_, _, _, f) = decode_all(&spec_apng(0, 0, 0, false));
    assert_eq!(f.len(), 3);
    assert_eq!(px_at(&f[1].0, 4, 1, 1), B);
    assert_eq!(px_at(&f[1].0, 4, 0, 0), R);
    assert_eq!(px_at(&f[2].0, 4, 1, 1), B);
    assert_eq!(px_at(&f[2].0, 4, 0, 0), G);
    // Frame 1 disposed to background: its square clears before frame 2.
    let (_, _, _, f) = decode_all(&spec_apng(0, 1, 0, false));
    assert_eq!(px_at(&f[2].0, 4, 1, 1), T);
    assert_eq!(px_at(&f[2].0, 4, 3, 3), R);
    // Frame 1 disposed to previous: red returns under it.
    let (_, _, _, f) = decode_all(&spec_apng(0, 2, 0, false));
    assert_eq!(px_at(&f[2].0, 4, 1, 1), R);
    // Frame 0 disposed to background: frame 1 is drawn on transparency.
    let (_, _, _, f) = decode_all(&spec_apng(1, 0, 0, false));
    assert_eq!(px_at(&f[1].0, 4, 0, 0), T);
    assert_eq!(px_at(&f[1].0, 4, 1, 1), B);
    // "Previous" on the first frame is read as "background".
    let (_, _, _, f) = decode_all(&spec_apng(2, 0, 0, false));
    assert_eq!(px_at(&f[1].0, 4, 0, 0), T);
    // Blend source replaces with the translucent blue; over mixes it.
    let (_, _, _, f) = decode_all(&spec_apng(0, 0, 0, true));
    assert_eq!(px_at(&f[1].0, 4, 1, 1), [0, 0, 255, 128]);
    let (_, _, _, f) = decode_all(&spec_apng(0, 0, 1, true));
    let p = px_at(&f[1].0, 4, 1, 1);
    assert_eq!(p[3], 255);
    assert!(
        (p[0] as i32 - 127).abs() <= 1 && (p[2] as i32 - 128).abs() <= 1,
        "{p:?}"
    );
}

#[test]
fn apng_default_image_outside_the_animation_and_invalid_animations() {
    // IDAT without an fcTL before it: shown by plain decoders, not a frame.
    let mut o = imagefx::png::SIGNATURE.to_vec();
    chunk(&mut o, b"IHDR", &ihdr(2, 2, 8, 6, 0));
    chunk(&mut o, b"acTL", &[0, 0, 0, 1, 0, 0, 0, 0]);
    chunk(&mut o, b"IDAT", &solid(2, 2, [9, 9, 9, 255]));
    chunk(&mut o, b"fcTL", &fctl(0, 2, 2, 0, 0, 100, 0, 0));
    chunk(&mut o, b"fdAT", &fdat(1, &solid(2, 2, [7, 7, 7, 255])));
    chunk(&mut o, b"IEND", &[]);
    let (_, _, _, f) = decode_all(&o);
    assert_eq!(f.len(), 1);
    assert_eq!(px_at(&f[0].0, 2, 0, 0), [7, 7, 7, 255]);
    // A frame outside the image, or sequence numbers out of order: the
    // default image alone.
    for bad in [
        fctl(1, 2, 2, 1, 1, 100, 0, 0),
        fctl(5, 1, 1, 0, 0, 100, 0, 0),
    ] {
        let mut o = imagefx::png::SIGNATURE.to_vec();
        chunk(&mut o, b"IHDR", &ihdr(2, 2, 8, 6, 0));
        chunk(&mut o, b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]);
        chunk(&mut o, b"fcTL", &fctl(0, 2, 2, 0, 0, 100, 0, 0));
        chunk(&mut o, b"IDAT", &solid(2, 2, [9, 9, 9, 255]));
        chunk(&mut o, b"fcTL", &bad);
        chunk(&mut o, b"fdAT", &fdat(2, &solid(1, 1, [7, 7, 7, 255])));
        chunk(&mut o, b"IEND", &[]);
        let d = Decoder::open(&o, LIMIT).unwrap();
        assert_eq!(d.frame_count(), 1);
        assert_eq!(d.repeat(), -1);
    }
}

/// Packs samples of `depth` bits, MSB first, a row at a time.
fn pack_row(samples: &[u16], depth: u8) -> Vec<u8> {
    if depth == 16 {
        return samples.iter().flat_map(|s| s.to_be_bytes()).collect();
    }
    if depth == 8 {
        return samples.iter().map(|&s| s as u8).collect();
    }
    let per = 8 / depth as usize;
    let mut out = vec![0u8; samples.len().div_ceil(per)];
    for (i, &s) in samples.iter().enumerate() {
        out[i / per] |= (s as u8) << (8 - depth as usize * (i % per + 1));
    }
    out
}

#[test]
fn every_colour_type_depth_and_interlace() {
    let mut seed = 77u32;
    let combos: &[(u8, &[u8])] = &[
        (0, &[1, 2, 4, 8, 16]),
        (2, &[8, 16]),
        (3, &[1, 2, 4, 8]),
        (4, &[8, 16]),
        (6, &[8, 16]),
    ];
    for &(ct, depths) in combos {
        for &depth in depths {
            for interlace in [0u8, 1] {
                for &(w, h) in &[(1usize, 1usize), (5, 3), (9, 11), (16, 2)] {
                    let channels = match ct {
                        0 | 3 => 1,
                        2 => 3,
                        4 => 2,
                        _ => 4,
                    };
                    let max = if ct == 3 {
                        1u32 << depth.min(8)
                    } else {
                        1u32 << depth
                    };
                    let n_pal = (max as usize).min(256);
                    let samples: Vec<Vec<u16>> = (0..h)
                        .map(|_| {
                            (0..w * channels)
                                .map(|_| (rnd(&mut seed) % max) as u16)
                                .collect()
                        })
                        .collect();
                    let palette: Vec<[u8; 3]> = (0..n_pal)
                        .map(|_| {
                            [
                                rnd(&mut seed) as u8,
                                rnd(&mut seed) as u8,
                                rnd(&mut seed) as u8,
                            ]
                        })
                        .collect();
                    let alphas: Vec<u8> = (0..n_pal / 2).map(|_| rnd(&mut seed) as u8).collect();
                    let key: Option<Vec<u16>> = match ct {
                        0 => Some(vec![samples[0][0]]),
                        2 => Some(samples[0][..3].to_vec()),
                        _ => None,
                    };
                    let to8 = |v: u16| -> u8 {
                        match depth {
                            16 => ((v as u32 * 255 + 32767) / 65535) as u8,
                            8 => v as u8,
                            d => (v as u32 * 255 / ((1u32 << d) - 1)) as u8,
                        }
                    };
                    // Expected RGBA.
                    let mut want = Vec::new();
                    for row in &samples {
                        for x in 0..w {
                            let s = &row[x * channels..x * channels + channels];
                            let px = match ct {
                                0 => {
                                    let g = to8(s[0]);
                                    [
                                        g,
                                        g,
                                        g,
                                        if key.as_deref() == Some(&s[..1]) {
                                            0
                                        } else {
                                            255
                                        },
                                    ]
                                }
                                2 => [
                                    to8(s[0]),
                                    to8(s[1]),
                                    to8(s[2]),
                                    if key.as_deref() == Some(s) { 0 } else { 255 },
                                ],
                                3 => {
                                    let c = palette[s[0] as usize];
                                    [
                                        c[0],
                                        c[1],
                                        c[2],
                                        alphas.get(s[0] as usize).copied().unwrap_or(255),
                                    ]
                                }
                                4 => [to8(s[0]), to8(s[0]), to8(s[0]), to8(s[1])],
                                _ => [to8(s[0]), to8(s[1]), to8(s[2]), to8(s[3])],
                            };
                            want.extend_from_slice(&px);
                        }
                    }
                    // Raw rows, interlaced or not, with assorted filters.
                    let bits = channels * depth as usize;
                    let bpp = (bits / 8).max(1);
                    let mut raw = Vec::new();
                    let passes: Vec<(usize, usize, usize, usize)> = if interlace == 1 {
                        vec![
                            (0, 0, 8, 8),
                            (4, 0, 8, 8),
                            (0, 4, 4, 8),
                            (2, 0, 4, 4),
                            (0, 2, 2, 4),
                            (1, 0, 2, 2),
                            (0, 1, 1, 2),
                        ]
                    } else {
                        vec![(0, 0, 1, 1)]
                    };
                    for (x0, y0, dx, dy) in passes {
                        let xs: Vec<usize> = (x0..w).step_by(dx).collect();
                        if xs.is_empty() {
                            continue;
                        }
                        let mut prior: Option<Vec<u8>> = None;
                        for y in (y0..h).step_by(dy) {
                            let s: Vec<u16> = xs
                                .iter()
                                .flat_map(|&x| {
                                    samples[y][x * channels..x * channels + channels].to_vec()
                                })
                                .collect();
                            let row = pack_row(&s, depth);
                            let kind = (rnd(&mut seed) % 5) as u8;
                            raw.push(kind);
                            let up = |i: usize| prior.as_ref().map_or(0, |p| p[i]);
                            let mut filtered = Vec::new();
                            for i in 0..row.len() {
                                let a = if i >= bpp { row[i - bpp] } else { 0 };
                                let b = up(i);
                                let c = if i >= bpp { up(i - bpp) } else { 0 };
                                let pred = match kind {
                                    0 => 0,
                                    1 => a,
                                    2 => b,
                                    3 => ((a as u16 + b as u16) / 2) as u8,
                                    _ => {
                                        let p = a as i16 + b as i16 - c as i16;
                                        let (pa, pb, pc) = (
                                            (p - a as i16).abs(),
                                            (p - b as i16).abs(),
                                            (p - c as i16).abs(),
                                        );
                                        if pa <= pb && pa <= pc {
                                            a
                                        } else if pb <= pc {
                                            b
                                        } else {
                                            c
                                        }
                                    }
                                };
                                filtered.push(row[i].wrapping_sub(pred));
                            }
                            raw.extend_from_slice(&filtered);
                            prior = Some(row);
                        }
                    }
                    // Split the data over two IDAT chunks.
                    let z = zlib_compress(&raw, 6);
                    let mid = z.len() / 2;
                    let mut o2 = imagefx::png::SIGNATURE.to_vec();
                    chunk(
                        &mut o2,
                        b"IHDR",
                        &ihdr(w as u32, h as u32, depth, ct, interlace),
                    );
                    chunk(&mut o2, b"tEXt", b"Comment\0skipped");
                    if ct == 3 {
                        let plte: Vec<u8> = palette.iter().flatten().copied().collect();
                        chunk(&mut o2, b"PLTE", &plte);
                        chunk(&mut o2, b"tRNS", &alphas);
                    }
                    if let Some(k) = &key {
                        let t: Vec<u8> = k.iter().flat_map(|v| v.to_be_bytes()).collect();
                        chunk(&mut o2, b"tRNS", &t);
                    }
                    chunk(&mut o2, b"IDAT", &z[..mid]);
                    chunk(&mut o2, b"IDAT", &z[mid..]);
                    chunk(&mut o2, b"IEND", &[]);
                    let (_, _, _, f) = decode_all(&o2);
                    assert!(
                        f[0].0 == want,
                        "type {ct} depth {depth} interlace {interlace} {w}x{h}"
                    );
                }
            }
        }
    }
}

// ---- GIF ----

/// Writes an image block's LZW data for `indices` (minimum code size 8).
fn lzw(indices: &[u8], mcs: u8) -> Vec<u8> {
    let mut out = Vec::new();
    imagefx::lzw::LzwEncoder::new().encode(indices, mcs, &mut out);
    out
}

/// A hand-made GIF: global palette, a comment, a loop count, an
/// interlaced frame with a local palette, disposal 3 and 2.
fn handmade_gif() -> (Vec<u8>, Vec<[u8; 3]>, Vec<[u8; 3]>) {
    let global: Vec<[u8; 3]> = vec![[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0]];
    let local: Vec<[u8; 3]> = vec![[10, 20, 30], [40, 50, 60], [70, 80, 90], [100, 110, 120]];
    let (w, h) = (6u16, 10u16);
    let mut o = b"GIF89a".to_vec();
    o.extend_from_slice(&w.to_le_bytes());
    o.extend_from_slice(&h.to_le_bytes());
    o.extend_from_slice(&[0x80 | 1, 0, 0]);
    for c in &global {
        o.extend_from_slice(c);
    }
    o.extend_from_slice(&[0x21, 0xff, 11]);
    o.extend_from_slice(b"NETSCAPE2.0");
    o.extend_from_slice(&[3, 1, 5, 0, 0]);
    o.extend_from_slice(&[0x21, 0xfe, 5]);
    o.extend_from_slice(b"hello");
    o.extend_from_slice(&[3]);
    o.extend_from_slice(b"!!!");
    o.push(0);
    // Frame 0: full, colour 1 with a column of 2; disposal 1, 30 cs.
    o.extend_from_slice(&[0x21, 0xf9, 4, 1 << 2, 30, 0, 0, 0]);
    o.push(0x2c);
    for v in [0u16, 0, w, h] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o.push(0);
    let f0: Vec<u8> = (0..w as usize * h as usize)
        .map(|i| if i % 6 == 0 { 2 } else { 1 })
        .collect();
    o.extend_from_slice(&lzw(&f0, 2));
    // Frame 1: 4x8 at (1, 1), interlaced, local palette, transparent
    // index 3, disposal 3 (restore previous).
    o.extend_from_slice(&[0x21, 0xf9, 4, (3 << 2) | 1, 10, 0, 3, 0]);
    o.push(0x2c);
    for v in [1u16, 1, 4, 8] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o.push(0x80 | 0x40 | 1);
    for c in &local {
        o.extend_from_slice(c);
    }
    // Rows in display order: row y has value y % 4.
    let rows: Vec<usize> = [(0, 8), (4, 8), (2, 4), (1, 2)]
        .iter()
        .flat_map(|&(s, st)| (s..8).step_by(st))
        .collect();
    let f1: Vec<u8> = rows.iter().flat_map(|&y| [(y % 4) as u8; 4]).collect();
    o.extend_from_slice(&lzw(&f1, 2));
    // Frame 2: 2x2 at (0, 0) colour 3; disposal 2.
    o.extend_from_slice(&[0x21, 0xf9, 4, 2 << 2, 0, 0, 0, 0]);
    o.push(0x2c);
    for v in [0u16, 0, 2, 2] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o.push(0);
    o.extend_from_slice(&lzw(&[3, 3, 3, 3], 2));
    // Frame 3: 1x1 at (5, 9), colour 0.
    o.push(0x2c);
    for v in [5u16, 9, 1, 1] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o.push(0);
    o.extend_from_slice(&lzw(&[0], 2));
    o.push(0x3b);
    (o, global, local)
}

#[test]
fn gif_decoder_features() {
    let (bytes, global, local) = handmade_gif();
    let d = imagefx::gifdec::GifDecoder::open(&bytes, LIMIT).unwrap();
    assert_eq!(d.repeat, Some(5));
    assert_eq!(d.comments, vec![b"hello!!!".to_vec()]);
    assert_eq!(d.frames.len(), 4);
    let (w, h, repeat, f) = decode_all(&bytes);
    assert_eq!((w, h, repeat), (6, 10, 5));
    assert_eq!(f[0].1, 300);
    let rgba = |c: [u8; 3]| [c[0], c[1], c[2], 255];
    assert_eq!(px_at(&f[0].0, 6, 0, 0), rgba(global[2]));
    assert_eq!(px_at(&f[0].0, 6, 1, 0), rgba(global[1]));
    // Frame 1: interlaced rows in place; index 3 transparent shows frame 0.
    for y in 0..8 {
        let p = px_at(&f[1].0, 6, 2, 1 + y);
        if y % 4 == 3 {
            assert_eq!(p, rgba(global[1]), "row {y}");
        } else {
            assert_eq!(p, rgba(local[y % 4]), "row {y}");
        }
    }
    // Frame 2: frame 1 restored away; 2x2 green-ish colour 3.
    assert_eq!(px_at(&f[2].0, 6, 2, 1), rgba(global[1]));
    assert_eq!(px_at(&f[2].0, 6, 0, 0), rgba(global[3]));
    // Frame 3: frame 2 cleared to transparent.
    assert_eq!(px_at(&f[3].0, 6, 0, 0), [0, 0, 0, 0]);
    assert_eq!(px_at(&f[3].0, 6, 5, 9), rgba(global[0]));
    // Agrees with the independent test-kit decoder.
    let t = decode_gif(&bytes).unwrap();
    for (a, b) in t.frames.iter().zip(&f) {
        assert!(a.rgba == b.0);
    }
    // Raw frames: the file's own indices and palettes.
    let mut d = imagefx::gifdec::GifDecoder::open(&bytes, LIMIT).unwrap();
    let (_, idx, pal) = d.next_raw().unwrap();
    assert_eq!(idx, &f0_of(6, 10)[..]);
    assert_eq!(pal, &global[..]);
    let (k, idx, pal) = d.next_raw().unwrap();
    assert_eq!(k, 1);
    assert_eq!(pal, &local[..]);
    assert_eq!(idx.len(), 32);
    assert!((0..8).all(|y| idx[y * 4] == (y % 4) as u8));
}

fn f0_of(w: usize, h: usize) -> Vec<u8> {
    (0..w * h).map(|i| if i % 6 == 0 { 2 } else { 1 }).collect()
}

#[test]
fn gif_encoder_output_decodes_identically_to_the_test_kit() {
    let (w, h) = (20usize, 12usize);
    let palette: Vec<[u8; 3]> = (0..7).map(|i| [i * 30, 255 - i * 30, i * 11]).collect();
    let mut g = GifEncoder::new(GifOptions {
        width: w as u16,
        height: h as u16,
        repeat: 0,
        global_palette: Some(palette.clone()),
        optimize: true,
    });
    let mut seed = 5u32;
    for t in 0..12 {
        let codes: Vec<u16> = (0..w * h)
            .map(|i| match rnd(&mut seed) % 9 {
                0 if t > 0 => KEEP,
                1 => CLEAR,
                _ => ((i / 3 + t) % 7) as u16,
            })
            .collect();
        g.push(&codes, None, 40 + t as u32 * 10);
    }
    let bytes = g.finish();
    let (_, _, repeat, f) = decode_all(&bytes);
    assert_eq!(repeat, 0);
    let t = decode_gif(&bytes).unwrap();
    assert_eq!(t.frames.len(), f.len());
    for (a, b) in t.frames.iter().zip(&f) {
        assert!(a.rgba == b.0);
        assert_eq!(a.delay_cs as u32 * 10, b.1);
    }
}

#[test]
fn gif_robustness() {
    let (bytes, _, _) = handmade_gif();
    // Truncated anywhere: never panics; keeps what it has.
    for cut in 0..bytes.len() {
        if let Ok(mut d) = Decoder::open(&bytes[..cut], LIMIT) {
            while d.next_frame().is_some() {}
        }
    }
    // No trailer, junk after: fine.
    let (_, _, _, f) = decode_all(&bytes[..bytes.len() - 1]);
    assert_eq!(f.len(), 4);
    // Logical screen of size 0: the frames' extent.
    let mut z = bytes.clone();
    z[6..10].copy_from_slice(&[0, 0, 0, 0]);
    let (w, h, _, _) = decode_all(&z);
    assert_eq!((w, h), (6, 10));
    // Not a GIF / no frames.
    assert!(matches!(
        Decoder::open(b"GIF89a", LIMIT),
        Err(DecodeError::NoFrames)
    ));
    assert!(matches!(
        Decoder::open(b"nope", LIMIT),
        Err(DecodeError::Unknown)
    ));
    // A huge logical screen is refused before anything is allocated.
    let mut big = bytes.clone();
    big[6..10].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
    assert!(matches!(
        Decoder::open(&big, 1 << 20),
        Err(DecodeError::TooLarge)
    ));
}

#[test]
fn hostile_inputs_never_panic() {
    let (gif, _, _) = handmade_gif();
    let apng = encode_apng(
        &sprite(12, 8, 4, true),
        12,
        8,
        &[100; 4],
        PngOptions::default(),
    );
    let png = spec_apng(0, 2, 1, true);
    let mut seed = 123u32;
    for base in [&gif, &apng, &png] {
        for cut in (0..base.len()).step_by(3) {
            if let Ok(mut d) = Decoder::open(&base[..cut], LIMIT) {
                while d.next_frame().is_some() {}
            }
        }
        for _ in 0..3000 {
            let mut m = base.clone();
            for _ in 0..1 + rnd(&mut seed) % 4 {
                let i = rnd(&mut seed) as usize % m.len();
                m[i] = rnd(&mut seed) as u8;
            }
            if let Ok(mut d) = Decoder::open(&m, LIMIT) {
                assert!(d.width() * d.height() <= LIMIT);
                while d.next_frame().is_some() {}
                if let Decoder::Gif(g) = &mut d {
                    g.rewind();
                    while g.next_raw().is_some() {}
                }
            }
        }
    }
    // Random bytes behind real signatures.
    for _ in 0..2000 {
        let len = rnd(&mut seed) as usize % 200;
        for sig in [&b"GIF89a"[..], &imagefx::png::SIGNATURE[..]] {
            let mut m = sig.to_vec();
            m.extend((0..len).map(|_| rnd(&mut seed) as u8));
            if let Ok(mut d) = Decoder::open(&m, LIMIT) {
                while d.next_frame().is_some() {}
            }
        }
    }
}

#[test]
fn png_kind_and_limits() {
    let png = imagefx::encode_png(&[1, 2, 3, 255], 1, 1, 6);
    let d = Decoder::open(&png, LIMIT).unwrap();
    assert_eq!(d.kind(), Kind::Png);
    let mut o = imagefx::png::SIGNATURE.to_vec();
    chunk(&mut o, b"IHDR", &ihdr(100_000, 100_000, 8, 6, 0));
    chunk(&mut o, b"IDAT", &zlib_compress(&[0; 10], 6));
    chunk(&mut o, b"IEND", &[]);
    assert!(matches!(
        Decoder::open(&o, LIMIT),
        Err(DecodeError::TooLarge)
    ));
    // A bad CRC on the header: refused; a damaged IDAT keeps decoded rows.
    let mut bad = png.clone();
    bad[29] ^= 1;
    assert!(Decoder::open(&bad, LIMIT).is_err());
}
