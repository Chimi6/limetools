//! The runtime against a textbook reference interpreter, on small random
//! models that use every operator and every kernel path: Winograd F(2,3)
//! and F(4,3), the implicit GEMM (stride 2, dilations 2 and 4, 1x1, a
//! channel count that is not a multiple of 8), the dot-product kernel,
//! concatenations read in place and copied, odd sizes, one and several
//! threads.

use matte::testkit::{Builder, mini_isnet, random_input, reference, tensor_of};
use matte::{Error, Model, Session};

fn compare(
    model_bytes: &[u8],
    h: usize,
    w: usize,
    seed: u64,
    winograd: usize,
    threads: usize,
) -> (f64, Vec<f32>) {
    let model = Model::parse(model_bytes.to_vec()).unwrap();
    let input = random_input(seed, h, w);
    let refs = reference(&model, &tensor_of(&input, h, w));
    let want = refs[model.output].as_ref().unwrap().clone();
    let mut s = Session::new(model, threads);
    s.set_winograd(winograd);
    let (got, oh, ow) = s.infer_nchw(&input, h, w, &mut |_, _| true).unwrap();
    assert_eq!((oh, ow), (want.h, want.w));
    let scale = want.d.iter().fold(0f64, |m, v| m.max(v.abs())).max(1e-6);
    let err = got
        .iter()
        .zip(&want.d)
        .map(|(a, b)| (*a as f64 - b).abs())
        .fold(0f64, f64::max);
    (err / scale, got)
}

/// The mini IS-Net without its final sigmoid, so errors are not squashed.
fn mini_logits(seed: u64) -> Vec<u8> {
    let full = mini_isnet(seed, 64);
    // The last op is the sigmoid; point the output at its input instead.
    let model = Model::parse(full.clone()).unwrap();
    let last = *model.ops.last().unwrap();
    let matte::format::Op::Sigmoid { input, .. } = last else {
        panic!("mini_isnet ends with a sigmoid")
    };
    let mut bytes = full;
    // Header word 5 (byte 12 + 20) is the output tensor.
    bytes[32..36].copy_from_slice(&(input as u32).to_le_bytes());
    bytes
}

#[test]
fn mini_isnet_matches_reference_every_method() {
    let bytes = mini_logits(7);
    for &(h, w) in &[(64, 64), (48, 40), (37, 53), (30, 66)] {
        for winograd in [0, 2, 4] {
            for threads in [1, 3] {
                let (err, _) = compare(&bytes, h, w, 11, winograd, threads);
                assert!(
                    err < 2e-5,
                    "{h}x{w} winograd {winograd} threads {threads}: relative error {err:e}"
                );
            }
        }
    }
}

#[test]
fn threads_do_not_change_results() {
    let bytes = mini_isnet(3, 64);
    for winograd in [0, 2, 4] {
        let (_, one) = compare(&bytes, 64, 64, 5, winograd, 1);
        for threads in [2, 4, 7] {
            let (_, many) = compare(&bytes, 64, 64, 5, winograd, threads);
            assert!(
                one.iter()
                    .zip(&many)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "winograd {winograd} threads {threads}"
            );
        }
    }
}

#[test]
fn wide_convolutions_every_method() {
    // Channel counts like IS-Net's deep stages, odd spatial sizes, and a
    // two-source (concatenated) input.
    let mut b = Builder::new(9, 24);
    let a = b.conv(0, 64, 3, 1, 1, 1, true);
    let c = b.conv(a, 40, 3, 1, 1, 1, true);
    let cat = b.concat(c, a);
    let d = b.conv(cat, 72, 3, 1, 1, 1, false);
    let e = b.conv(d, 24, 3, 1, 8, 8, true);
    let f = b.conv(e, 3, 3, 1, 1, 1, true);
    let g = b.conv(f, 1, 1, 1, 1, 0, false);
    let bytes = b.finish(g);
    for &(h, w) in &[(24, 24), (19, 27), (9, 10)] {
        for winograd in [0, 2, 4] {
            let (err, _) = compare(&bytes, h, w, 1, winograd, 2);
            assert!(err < 2e-5, "{h}x{w} winograd {winograd}: {err:e}");
        }
    }
}

#[test]
fn progress_counts_up_and_cancels() {
    let model = Model::parse(mini_isnet(1, 64)).unwrap();
    let mut s = Session::new(model, 2);
    let input = random_input(2, 64, 64);
    let mut seen = Vec::new();
    s.infer_nchw(&input, 64, 64, &mut |d, t| {
        seen.push((d, t));
        true
    })
    .unwrap();
    assert!(
        seen.windows(2)
            .all(|w| w[0].0 <= w[1].0 && w[0].1 == w[1].1)
    );
    let (last, total) = *seen.last().unwrap();
    assert_eq!(last, total);
    assert!(total > 0);
    let mut calls = 0;
    let r = s.infer_nchw(&input, 64, 64, &mut |_, _| {
        calls += 1;
        calls < 4
    });
    assert_eq!(r.unwrap_err(), Error::Cancelled);
    // The session still works after a cancelled run.
    assert!(s.infer_nchw(&input, 64, 64, &mut |_, _| true).is_ok());
}

#[test]
fn masks_have_the_picture_size() {
    let model = Model::parse(mini_isnet(4, 64)).unwrap();
    let mut s = Session::new(model, 3);
    for &(w, h) in &[(1, 1), (64, 64), (100, 37), (31, 200)] {
        let rgba: Vec<u8> = (0..w * h * 4).map(|i| (i * 37 % 251) as u8).collect();
        let m = s.mask_rgba(&rgba, w, h, 0, &mut |_, _| true).unwrap();
        assert_eq!(m.len(), w * h);
    }
    assert_eq!(
        s.mask_rgba(&[0; 7], 1, 2, 0, &mut |_, _| true).unwrap_err(),
        Error::BadInput
    );
    // An input too small for the downsampling.
    assert_eq!(
        s.mask_rgba(&[0; 4], 1, 1, 2, &mut |_, _| true).unwrap_err(),
        Error::TooSmall
    );
}

#[test]
fn hostile_model_files_are_refused() {
    let good = mini_isnet(2, 64);
    assert!(Model::parse(good.clone()).is_ok());
    assert!(Model::parse(Vec::new()).is_err());
    assert!(Model::parse(b"LTMATTE2xxxxxxxx".to_vec()).is_err());
    // Every truncation fails cleanly.
    for cut in (0..good.len()).step_by(97) {
        assert!(Model::parse(good[..cut].to_vec()).is_err(), "cut at {cut}");
    }
    // Every single corrupted header word either parses or fails; never panics.
    let words = (u32::from_le_bytes([good[8], good[9], good[10], good[11]]) as usize).min(400);
    for i in 0..words {
        for v in [0u32, 1, 2, 7, 0xffff, u32::MAX, 0x8000_0000] {
            let mut bad = good.clone();
            bad[12 + 4 * i..16 + 4 * i].copy_from_slice(&v.to_le_bytes());
            if let Ok(m) = Model::parse(bad) {
                // A model that parses must also run or fail cleanly.
                let mut s = Session::new(m, 1);
                let _ = s.mask_rgba(&[128; 64 * 64 * 4], 64, 64, 0, &mut |_, _| true);
            }
        }
    }
}
