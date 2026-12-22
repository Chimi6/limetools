//! End-to-end: encode, decode with the test kit's decoder (which composites
//! frames the way browsers do), and check pixels, timing and structure.

use imagefx::testkit::{decode_gif, mean_delta_e, psnr, synthetic_clip};
use imagefx::*;

fn rgba_of(indices: &[u8], palette: &[[u8; 3]], transparent: Option<u8>) -> Vec<u8> {
    indices
        .iter()
        .flat_map(|&i| {
            if Some(i) == transparent {
                [0, 0, 0, 0]
            } else {
                let c = palette[i as usize];
                [c[0], c[1], c[2], 255]
            }
        })
        .collect()
}

/// Compares composited frames to expected RGBA, treating every
/// transparent pixel as equal whatever its colour bytes.
fn same_picture(a: &[u8], b: &[u8]) -> bool {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .all(|(p, q)| (p[3] == 0 && q[3] == 0) || p == q)
}

/// A small pixel-art animation: a sprite walking over a background, with
/// a few colours, transparent margins that come and go.
fn sprite_frames(w: usize, h: usize, n: usize) -> (Vec<Vec<u8>>, Vec<[u8; 3]>) {
    let palette = vec![
        [20, 20, 40],
        [200, 60, 60],
        [240, 220, 120],
        [60, 160, 90],
        [255, 255, 255],
    ];
    let frames = (0..n)
        .map(|t| {
            let mut idx = vec![0u8; w * h];
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    idx[i] = if y > h * 3 / 4 { 3 } else { 0 };
                    let sx = (t * 3) % w;
                    if x >= sx && x < sx + 6 && y >= h / 2 && y < h / 2 + 8 {
                        idx[i] = if (x + y + t) % 3 == 0 { 2 } else { 1 };
                    }
                    // Transparent corner that grows, then disappears.
                    if x < (t % 5) * 2 && y < 4 {
                        idx[i] = 255;
                    }
                }
            }
            idx
        })
        .collect::<Vec<_>>();
    let rgba = frames
        .iter()
        .map(|f| rgba_of(f, &palette, Some(255)))
        .collect();
    (rgba, palette)
}

#[test]
fn few_colours_round_trip_exactly() {
    let (w, h, n) = (40, 24, 12);
    let (frames, _) = sprite_frames(w, h, n);
    for mode in [PaletteMode::Global, PaletteMode::PerFrame] {
        for optimize in [true, false] {
            let mut enc = AnimEncoder::new(AnimOptions {
                width: w as u16,
                height: h as u16,
                palette: mode,
                optimize,
                quality: 100,
                ..Default::default()
            });
            for f in &frames {
                enc.observe(f);
            }
            let mut bytes = Vec::new();
            for f in &frames {
                enc.push(f, 100);
                bytes.extend(enc.take());
            }
            bytes.extend(enc.finish());
            let d = decode_gif(&bytes).expect("decodes");
            assert_eq!((d.width, d.height), (w, h));
            assert_eq!(d.frames.len(), n, "{mode:?} optimize {optimize}");
            for (k, (got, want)) in d.frames.iter().zip(&frames).enumerate() {
                assert!(
                    same_picture(&got.rgba, want),
                    "{mode:?} optimize {optimize}: frame {k} differs"
                );
                assert_eq!(got.delay_cs, 10);
            }
            assert_eq!(d.repeat, Some(0));
            assert_eq!(d.global_palette.is_some(), mode == PaletteMode::Global);
        }
    }
}

#[test]
fn indexed_frames_with_disposal_and_transparency() {
    // Palette-exact path (Pixel Studio): index 5 is transparent.
    let (w, h) = (16usize, 10usize);
    let palette: Vec<[u8; 3]> = vec![
        [0, 0, 0],
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [255, 255, 0],
        [9, 9, 9],
    ];
    let t = 5u8;
    let mut frames: Vec<Vec<u8>> = Vec::new();
    // Frame 0: a red square on transparency.
    let mut f = vec![t; w * h];
    for y in 2..6 {
        for x in 2..6 {
            f[y * w + x] = 1;
        }
    }
    frames.push(f.clone());
    // Frame 1: the square moves right: old pixels must turn transparent.
    let mut g = vec![t; w * h];
    for y in 2..6 {
        for x in 8..12 {
            g[y * w + x] = 1;
        }
    }
    frames.push(g.clone());
    // Frame 2: the same (merged into frame 1's delay).
    frames.push(g.clone());
    // Frame 3: everything transparent.
    frames.push(vec![t; w * h]);
    // Frame 4: full green.
    frames.push(vec![2; w * h]);
    let colors: Vec<[u8; 3]> = palette
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != t as usize)
        .map(|(_, &c)| c)
        .collect();
    // The encoder takes codes: indices into the palette without the
    // transparent entry, CLEAR for transparent.
    let mut enc = GifEncoder::new(GifOptions {
        width: w as u16,
        height: h as u16,
        repeat: 2,
        global_palette: Some(colors.clone()),
        optimize: true,
    });
    for f in &frames {
        let codes: Vec<u16> = f
            .iter()
            .map(|&v| {
                if v == t {
                    CLEAR
                } else if v > t {
                    v as u16 - 1
                } else {
                    v as u16
                }
            })
            .collect();
        enc.push(&codes, None, 50);
    }
    let bytes = enc.finish();
    let d = decode_gif(&bytes).expect("decodes");
    assert_eq!(d.repeat, Some(2));
    // Frames 1 and 2 merge.
    assert_eq!(d.frames.len(), 4);
    let delays: Vec<u16> = d.frames.iter().map(|f| f.delay_cs).collect();
    assert_eq!(delays, [5, 10, 5, 5]);
    let expected = [&frames[0], &frames[1], &frames[3], &frames[4]];
    for (k, (got, want)) in d.frames.iter().zip(expected).enumerate() {
        assert!(
            same_picture(&got.rgba, &rgba_of(want, &palette, Some(t))),
            "frame {k}"
        );
    }
    // Frame 0 is only the square's rectangle.
    assert_eq!(d.frames[0].rect, [2, 2, 4, 4]);
    // Frame 0 is disposed to background (its square vanishes in frame 1).
    assert_eq!(d.frames[0].disposal, 2);
}

#[test]
fn delays_do_not_drift() {
    let (w, h) = (8usize, 8usize);
    let mut enc = AnimEncoder::new(AnimOptions {
        width: 8,
        height: 8,
        ..Default::default()
    });
    // 15 fps for 2 seconds: 66.67 ms a frame given as alternating 67/66/67.
    let frames: Vec<Vec<u8>> = (0..30u8)
        .map(|k| [k * 8, 255 - k * 8, 0, 255].repeat(w * h))
        .collect();
    for f in &frames {
        enc.observe(f);
    }
    let mut time = 0.0f64;
    for f in &frames {
        let next = time + 1000.0 / 15.0;
        enc.push(f, (next.round() - time.round()) as u32);
        time = next;
    }
    let d = decode_gif(&enc.finish()).unwrap();
    assert_eq!(d.frames.len(), 30);
    let total: u32 = d.frames.iter().map(|f| f.delay_cs as u32).sum();
    assert_eq!(total, 200);
    assert!(d.frames.iter().all(|f| f.delay_cs == 6 || f.delay_cs == 7));
    // Very short delays are not written below 2 cs (browsers would show 10).
    let mut enc = AnimEncoder::new(AnimOptions {
        width: 8,
        height: 8,
        repeat: -1,
        ..Default::default()
    });
    for k in 0..4u8 {
        enc.push(&[k * 60, 0, 0, 255].repeat(64), 5);
    }
    let d = decode_gif(&enc.finish()).unwrap();
    assert!(d.frames.iter().all(|f| f.delay_cs >= 2));
    assert_eq!(d.repeat, None);
}

fn encode_clip(frames: &[Vec<u8>], w: usize, h: usize, options: AnimOptions) -> Vec<u8> {
    let mut enc = AnimEncoder::new(AnimOptions {
        width: w as u16,
        height: h as u16,
        ..options
    });
    for f in frames {
        enc.observe(f);
    }
    let mut out = Vec::new();
    for f in frames {
        enc.push(f, 100);
        out.extend(enc.take());
    }
    out.extend(enc.finish());
    out
}

fn clip_quality(frames: &[Vec<u8>], gif: &[u8], w: usize, h: usize) -> (f64, f64) {
    let d = decode_gif(gif).expect("decodes");
    assert_eq!(d.frames.len(), frames.len());
    let mut p = 0.0;
    let mut e = 0.0;
    for (got, want) in d.frames.iter().zip(frames) {
        p += psnr(want, &got.rgba);
        e += mean_delta_e(want, &got.rgba, w, h).0;
    }
    (p / frames.len() as f64, e / frames.len() as f64)
}

#[test]
fn photographic_clip_quality_and_size() {
    let (w, h, n) = (160, 90, 10);
    let frames = synthetic_clip(w, h, n);
    let mut results = Vec::new();
    for dither in [
        Dither::FloydSteinberg,
        Dither::Atkinson,
        Dither::Bayer,
        Dither::BlueNoise,
        Dither::None,
    ] {
        for palette in [PaletteMode::Global, PaletteMode::PerFrame] {
            let gif = encode_clip(
                &frames,
                w,
                h,
                AnimOptions {
                    dither,
                    palette,
                    ..Default::default()
                },
            );
            let (p, e) = clip_quality(&frames, &gif, w, h);
            assert!(p > 31.0, "{dither:?} {palette:?}: PSNR {p:.2}");
            assert!(e < 1.5, "{dither:?} {palette:?}: dE2000 {e:.3}");
            results.push((dither, palette, gif.len(), p, e));
        }
    }
    // The frame-difference optimisation and temporal stability shrink the
    // file a lot for a clip whose background barely moves.
    let plain = encode_clip(
        &frames,
        w,
        h,
        AnimOptions {
            optimize: false,
            ..Default::default()
        },
    );
    let optimized = encode_clip(&frames, w, h, AnimOptions::default());
    assert!(
        optimized.len() * 10 < plain.len() * 9,
        "optimised {} vs plain {}",
        optimized.len(),
        plain.len()
    );
    // Fewer colours: smaller, still sane.
    let small = encode_clip(
        &frames,
        w,
        h,
        AnimOptions {
            colors: 16,
            ..Default::default()
        },
    );
    assert!(small.len() < optimized.len());
    let (p, _) = clip_quality(&frames, &small, w, h);
    assert!(p > 22.0, "16 colours: PSNR {p:.2}");
}

#[test]
fn single_image_api() {
    let (w, h) = (64usize, 32usize);
    let frames = synthetic_clip(w, h, 1);
    let mut img = frames[0].clone();
    img[3] = 0; // one transparent pixel
    let q = quantize_rgba(
        &img,
        w,
        h,
        &QuantizeOptions {
            max_colors: 32,
            speed: 3,
        },
        &RemapOptions::default(),
    );
    assert!(q.palette.len() <= 32);
    assert_eq!(q.transparent, Some((q.palette.len() - 1) as u8));
    assert_eq!(q.indices[0], q.transparent.unwrap());
    assert!(q.indices.iter().all(|&i| (i as usize) < q.palette.len()));
    assert!(!q.exact);
    // Remapping an image to the palette it already has is exact.
    let rgba = rgba_of(&q.indices, &q.palette, q.transparent);
    let opaque: Vec<[u8; 3]> = q.palette[..q.palette.len() - 1].to_vec();
    let r = remap_rgba(
        &rgba,
        w,
        h,
        &opaque,
        &RemapOptions {
            dither: Dither::None,
            strength: 1.0,
        },
    );
    assert!(r.exact);
    assert_eq!(r.indices, q.indices);
    // Few colours: an exact palette.
    let two: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            if i % 3 == 0 {
                [1, 2, 3, 255]
            } else {
                [200, 100, 0, 255]
            }
        })
        .collect();
    let q = quantize_rgba(
        &two,
        w,
        h,
        &QuantizeOptions::default(),
        &RemapOptions::default(),
    );
    assert!(q.exact && q.palette.len() == 2 && q.transparent.is_none());
}

#[test]
fn hostile_sizes() {
    for (w, h) in [(1usize, 1usize), (1, 300), (300, 1), (3, 2)] {
        let frames = synthetic_clip(w, h, 3);
        let gif = encode_clip(&frames, w, h, AnimOptions::default());
        let d = decode_gif(&gif).unwrap();
        assert_eq!((d.width, d.height), (w, h));
        assert!(!d.frames.is_empty());
    }
    // No frames at all: still a valid GIF.
    let mut enc = AnimEncoder::new(AnimOptions {
        width: 4,
        height: 4,
        ..Default::default()
    });
    let d = decode_gif(&enc.finish()).unwrap();
    assert_eq!(d.frames.len(), 1);
    // All transparent.
    let mut enc = AnimEncoder::new(AnimOptions {
        width: 4,
        height: 4,
        ..Default::default()
    });
    enc.push(&[0u8; 64], 100);
    enc.push(&[0u8; 64], 100);
    let d = decode_gif(&enc.finish()).unwrap();
    assert!(
        d.frames
            .iter()
            .all(|f| f.rgba.chunks_exact(4).all(|p| p[3] == 0))
    );
}

/// How far apart two pixels are, as the lossy setting measures it: the
/// levels a grey would have to be off to look as different.
fn levels(a: &[u8], b: &[u8]) -> f64 {
    let d = |i: usize| (a[i] as f64 - b[i] as f64).powi(2);
    ((2.0 * d(0) + 4.0 * d(1) + 3.0 * d(2)) / 9.0).sqrt()
}

#[test]
fn lossy_is_smaller_and_bounded() {
    let (w, h, n) = (160, 90, 8);
    let frames = synthetic_clip(w, h, n);
    // The same frames in few colours, so the palette is exact and every
    // difference is the lossy coder's.
    let frames: Vec<Vec<u8>> = frames
        .iter()
        .map(|f| {
            f.chunks_exact(4)
                .flat_map(|p| [p[0] / 52 * 51, p[1] / 52 * 51, p[2] / 64 * 85, 255])
                .collect()
        })
        .collect();
    let options = |lossy, palette| AnimOptions {
        lossy,
        palette,
        dither: Dither::None,
        quality: 100,
        ..Default::default()
    };
    for palette in [PaletteMode::Global, PaletteMode::PerFrame] {
        let mut size = usize::MAX;
        for lossy in [0u8, 60, 120, 200] {
            let gif = encode_clip(&frames, w, h, options(lossy, palette));
            assert!(
                gif.len() <= size,
                "{palette:?} {lossy}: {} after {size}",
                gif.len()
            );
            size = gif.len();
            let d = decode_gif(&gif).expect("decodes");
            assert_eq!(
                d.frames.iter().map(|f| f.delay_cs as usize).sum::<usize>(),
                n * 10
            );
            // Merged frames: compare on the timeline.
            let shown = d
                .frames
                .iter()
                .flat_map(|f| std::iter::repeat_n(&f.rgba, f.delay_cs as usize / 10));
            for (got, want) in shown.zip(&frames) {
                for (a, b) in got.chunks_exact(4).zip(want.chunks_exact(4)) {
                    assert_eq!(a[3], 255);
                    assert!(
                        levels(a, b) <= lossy as f64 * 0.3 + 1e-6,
                        "{lossy}: {a:?} for {b:?}"
                    );
                }
            }
        }
        let exact = encode_clip(&frames, w, h, options(0, palette));
        assert!(
            size * 2 < exact.len(),
            "{palette:?}: {size} of {}",
            exact.len()
        );
    }
}

#[test]
fn lossy_keeps_transparency() {
    let (w, h) = (40, 32);
    let (frames, _) = sprite_frames(w, h, 12);
    let gif = encode_clip(
        &frames,
        w,
        h,
        AnimOptions {
            lossy: 120,
            ..Default::default()
        },
    );
    let d = decode_gif(&gif).expect("decodes");
    let shown = d
        .frames
        .iter()
        .flat_map(|f| std::iter::repeat_n(&f.rgba, f.delay_cs as usize / 10));
    let mut count = 0;
    for (got, want) in shown.zip(&frames) {
        count += 1;
        for (a, b) in got.chunks_exact(4).zip(want.chunks_exact(4)) {
            assert_eq!(a[3], b[3]);
            assert!(b[3] == 0 || levels(a, b) <= 36.0 + 1e-6);
        }
    }
    assert_eq!(count, 12);
}

/// Each frame adds 200 new colours in its own strip: far more than 256 on
/// screen by the end, never more than 255 new in a frame.
#[test]
fn per_frame_palettes_hold_only_what_changes() {
    let (w, h) = (20, 60);
    let mut picture = vec![0u8; w * h * 4];
    let mut frames = Vec::new();
    for t in 0..6usize {
        for i in 0..200 {
            let at = (t * 200 + i) * 4;
            picture[at..at + 4].copy_from_slice(&[
                (i % 200) as u8,
                (t * 40) as u8,
                (i * 7 % 251) as u8,
                255,
            ]);
        }
        frames.push(picture.clone());
        frames.push(picture.clone());
    }
    let gif = encode_clip(
        &frames,
        w,
        h,
        AnimOptions {
            palette: PaletteMode::PerFrame,
            ..Default::default()
        },
    );
    let d = decode_gif(&gif).expect("decodes");
    assert_eq!(d.frames.len(), 6);
    for (k, f) in d.frames.iter().enumerate() {
        assert_eq!(f.delay_cs, 20);
        assert!(same_picture(&f.rgba, &frames[k * 2]), "frame {k}");
    }
}
