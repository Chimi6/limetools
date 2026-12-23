//! The runtime against a plain interpreter, and files that are wrong.

use vision::format::{HEAD, OP_WORDS};
use vision::testkit::{Rng, Writer, reference};
use vision::{Error, Net, Press, Runner};

/// A network with every op and both paddings, at any size.
fn every_op(rng: &mut Rng, h: usize, w: usize) -> Writer {
    let mut f = Writer::new(h, w, 4);
    let c1 = 1 + rng.below(20);
    let a = f.conv(rng, 0, 4, c1, 3, 2, 1, 2);
    let d = f.conv(rng, a, c1, 0, 5, 1, 1, 2);
    let e = f.conv(rng, d, c1, 0, 3, 2, 1, 1);
    let c2 = 1 + rng.below(12);
    let g = f.conv(rng, e, c1, c2, 1, 1, 0, 0);
    let g2 = f.conv(rng, g, c2, c2, 5, 1, 1, 0);
    let s = f.op([3, g, g2, 0, 0, 0, 0, 1, 0, 0]);
    let m = f.op([5, s, 0, 0, 0, 0, 0, 0, 0, 0]);
    let m = f.op([6, m, 0, 0, 0, 0, 0, 0, 0, 0]);
    let p = f.op([4, s, m, 0, 0, 0, 0, 2, 0, 0]);
    let p = f.op([4, p, s, 0, 0, 0, 0, 0, 0, 0]);
    let (rh, rw) = (h.div_ceil(2) as u32, w.div_ceil(2) as u32);
    let r = f.op([7, p, 0, rh, rw, 0, 0, 0, 0, 0]);
    let j = f.op([8, a, r, 0, 0, 0, 0, 0, 0, 0]);
    let v = f.conv(rng, j, c1 + c2, 9, 3, 1, 1, 0);
    f.conv(rng, v, 9, 1, 1, 1, 0, 0);
    f.op([6, f.ops.len() as u32, 0, 0, 0, 0, 0, 0, 0, 0]);
    f
}

#[test]
fn agrees_with_the_reference() {
    let mut rng = Rng(7);
    let mut done = 0;
    for (h, w) in [
        (16, 16),
        (17, 17),
        (24, 24),
        (31, 31),
        (13, 13),
        (6, 6),
        (32, 18),
    ] {
        for _ in 0..4 {
            let file = every_op(&mut rng, h, w).file();
            let net = Net::parse(&file).expect("a good file");
            let Ok(mut run) = Runner::new(&net) else {
                continue;
            };
            let input: Vec<f32> = (0..h * w * 4)
                .map(|_| rng.below(256) as f32 / 255.0)
                .collect();
            let want = reference(&net, &input);
            let mut got = Vec::new();
            // Twice: nothing of the first run may show in the second.
            for _ in 0..2 {
                run.run(
                    &mut |y, to| to.copy_from_slice(&input[y * w * 4..][..w * 4]),
                    &mut got,
                );
            }
            assert_eq!(got.len(), want.len());
            for (g, r) in got.iter().zip(&want) {
                assert!((*g as f64 - r).abs() < 2e-4, "{h} x {w}: {g} for {r}");
            }
            done += 1;
        }
    }
    assert!(done >= 24, "{done} ran");
}

#[test]
fn cut_short_or_too_long_is_refused() {
    let file = every_op(&mut Rng(1), 16, 16).file();
    for n in 0..file.len() {
        assert!(Net::parse(&file[..n]).is_err(), "{n} bytes");
    }
    let mut long = file.clone();
    long.extend([0, 0]);
    assert!(Net::parse(&long).is_err());
}

/// Every word of the head and the op table set to telling values, and
/// random damage besides. Each file is refused, or runs without a panic and
/// inside the limits.
#[test]
fn damaged_files_are_refused_or_harmless() {
    let mut rng = Rng(99);
    let good = every_op(&mut rng, 16, 16).file();
    let words = (HEAD + 15 * OP_WORDS * 4) / 4;
    let try_it = |file: &[u8]| {
        let Ok(net) = Net::parse(file) else { return 0 };
        let Ok(mut run) = Runner::new(&net) else {
            return 0;
        };
        assert!(run.bytes() < 512 << 20);
        if net.work < 20_000_000 {
            run.run(&mut |_, to| to.fill(0.5), &mut Vec::new());
        }
        1
    };
    let mut ran = 0;
    for at in 0..words {
        for v in [
            0,
            1,
            2,
            3,
            5,
            16,
            17,
            255,
            4096,
            65_535,
            1 << 20,
            1 << 31,
            u32::MAX,
        ] {
            let mut f = good.clone();
            f[at * 4..at * 4 + 4].copy_from_slice(&v.to_le_bytes());
            ran += try_it(&f);
        }
    }
    for _ in 0..4000 {
        let mut f = good.clone();
        for _ in 0..1 + rng.below(4) {
            let at = rng.below(f.len());
            f[at] = rng.bits() as u8;
        }
        ran += try_it(&f);
    }
    assert!(
        ran > 100,
        "only {ran} ran: the test does not reach the kernels"
    );
}

#[test]
fn a_file_cannot_ask_for_too_much() {
    // Work: large kernels on a large picture.
    let mut f = Writer::new(2048, 2048, 4);
    f.weights = vec![0; 4096 * 64 * 25];
    f.op([1, 0, 0, 64, 5, 1, 1, 0, 0, 0]);
    f.op([1, 1, 0, 4096, 5, 1, 1, 0, 0, 0]);
    assert!(matches!(Net::parse(&f.file()), Err(Error::BadModel(_))));
    // Memory: little work, much room.
    let mut f = Writer::new(2048, 2048, 4);
    f.weights = vec![0; 1024];
    f.op([1, 0, 0, 16, 1, 1, 0, 0, 0, 0]);
    f.op([8, 1, 1, 0, 0, 0, 0, 0, 0, 0]);
    let file = f.file();
    let net = Net::parse(&file).expect("within the work limit");
    assert!(matches!(Runner::new(&net), Err(Error::OutOfMemory)));
}

/// A small file whose ops all use the same weights would unpack to a copy
/// for each: 200 of 512 x 512 are 210 MB from half a megabyte.
#[test]
fn shared_weights_do_not_multiply_without_end() {
    let file = |ops: u32| {
        let mut f = Writer::new(1, 1, 512);
        f.weights = vec![0; 512 * 512 + 512];
        for i in 0..ops {
            f.op([1, i, 0, 512, 1, 1, 0, 0, 0, 512 * 512]);
        }
        f.file()
    };
    let few = file(3);
    assert!(Runner::new(&Net::parse(&few).expect("a good file")).is_ok());
    let many = file(200);
    assert!(many.len() < 600_000);
    let net = Net::parse(&many).expect("nothing wrong with its sizes");
    assert!(matches!(Runner::new(&net), Err(Error::OutOfMemory)));
}

#[test]
fn weights_must_be_numbers() {
    let mut f = every_op(&mut Rng(3), 16, 16);
    for bad in [0x7c00, 0xfc00, 0x7e00] {
        f.weights[5] = bad;
        assert!(Net::parse(&f.file()).is_err());
    }
}

#[test]
fn press_wants_its_own_network() {
    let f = every_op(&mut Rng(3), 16, 16).file();
    assert!(matches!(Press::new(&f), Err(Error::BadModel(_))));
    let mut f = Writer::new(512, 512, 4);
    f.weights = vec![0, 0, 0, 0x3c00, 0];
    f.op([1, 0, 0, 1, 1, 1, 0, 0, 0, 4]);
    f.op([6, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut p = Press::new(&f.file()).expect("a press network");
    assert_eq!(p.at(0.5, 0.5), Err(Error::BadInput), "no picture yet");
    let rgba = [10u8, 20, 30, 255].repeat(6);
    for (x, y) in [
        (-0.1, 0.5),
        (0.5, 1.1),
        (f32::NAN, 0.5),
        (0.5, f32::INFINITY),
    ] {
        assert_eq!(p.run(&rgba, 3, 2, x, y), Err(Error::BadInput));
    }
    assert_eq!(p.run(&rgba, 3, 3, 0.5, 0.5), Err(Error::BadInput));
    assert_eq!(p.run(&rgba, usize::MAX, 3, 0.5, 0.5), Err(Error::BadInput));
    // The disc comes back as sigmoid(1), the rest as sigmoid(0).
    let m = p.run(&rgba, 3, 2, 0.25, 0.75).expect("runs");
    assert_eq!((m[384 * 512 + 128], m[0]), (186, 128));
    assert_eq!(m.iter().filter(|&&v| v == 186).count(), 120);
}
