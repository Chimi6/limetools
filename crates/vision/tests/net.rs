//! The runtime against a plain interpreter, and files that are wrong.

use vision::format::{HEAD, OP_WORDS};
use vision::testkit::{Rng, Writer, reference};
use vision::{Error, Faces, Mesh, Net, Person, Press, Runner, Square};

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
    let v = f.conv(rng, j, c1 + c2, 9, 3, 1, 1, 3);
    let v = f.prelu(rng, v, 9);
    let wide = 9 + rng.below(9);
    let z = f.op([10, v, 0, wide as u32, 0, 0, 0, 0, 0, 0]);
    let c3 = 1 + rng.below(9);
    let act = rng.below(4) as u32;
    let u = f.double(rng, z, wide, c3, act);
    let big = f.op([11, u, 0, 0, 0, 0, 0, 0, 0, 0]);
    let k2 = f.conv(rng, u, c3, c3, 2, 2, 0, 0);
    let s = f.op([3, big, k2, 0, 0, 0, 0, 3, 0, 0]);
    let q = f.conv(rng, s, c3, 1, 1, 1, 0, 0);
    // A place whose tensor is read again and is an output besides.
    f.outputs = vec![q + 1, v, u];
    f.op([6, f.ops.len() as u32, 0, 0, 0, 0, 0, 0, 0, 0]);
    f
}

/// The ops a reader of text adds: other strides, paddings and activations.
fn text_ops(rng: &mut Rng, h: usize, w: usize) -> Writer {
    let mut f = Writer::new(h, w, 4);
    let c = 1 + rng.below(20);
    let a = f.conv(rng, 0, 4, c, 3, 2, 2, 4);
    let b = f.conv(rng, a, c, c, 2, 1, 1, 1);
    let m = f.op([15, a, 0, 0, 0, 0, 0, 0, 0, 0]);
    let s = f.op([3, b, m, 0, 0, 0, 0, 0, 0, 0]);
    let d = f.conv(rng, s, c, 0, 3, 3, 2, 4);
    let e = f.conv(rng, d, c, 0, 5, 1, 2, 5);
    let t = f.conv(rng, e, c, 0, 3, 2, 2, 6);
    let r = f.op([13, t, 0, 2 + rng.below(3) as u32, 0, 0, 0, 0, 0, 0]);
    let p = f.op([14, r, 0, 1 + rng.below(3) as u32, 2, 0, 0, 0, 0, 0]);
    f.outputs = vec![p, e, s];
    f
}

#[test]
fn agrees_with_the_reference() {
    compare(every_op);
}

#[test]
fn text_ops_agree_with_the_reference() {
    compare(text_ops);
}

#[test]
fn a_network_takes_another_size() {
    let mut rng = Rng(11);
    let file = text_ops(&mut rng, 24, 24).file();
    let mut run = Runner::new(&Net::parse(&file).expect("a good file")).expect("room");
    let mut got = Vec::new();
    for (h, w) in [(48, 200), (24, 9), (31, 77), (48, 200)] {
        let net = Net::sized(&file, Some((h, w))).expect("another size");
        run.resize(&net).expect("room");
        let input: Vec<f32> = (0..h * w * 4)
            .map(|_| rng.below(256) as f32 / 255.0)
            .collect();
        run.run(&mut |y, to| to.copy_from_slice(&input[y * w * 4..][..w * 4]));
        for (k, want) in reference(&net, &input).iter().enumerate() {
            run.read(k, &mut got);
            assert_eq!(got.len(), want.len());
            for (g, r) in got.iter().zip(want) {
                assert!(
                    (*g as f64 - r).abs() / r.abs().max(1.0) < 2e-4,
                    "{g} for {r}"
                );
            }
        }
    }
    assert!(Net::sized(&file, Some((0, 5))).is_err());
    assert!(Net::sized(&file, Some((5, 9999))).is_err());
}

fn compare(make: fn(&mut Rng, usize, usize) -> Writer) {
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
            let file = make(&mut rng, h, w).file();
            let net = Net::parse(&file).expect("a good file");
            let Ok(mut run) = Runner::new(&net) else {
                continue;
            };
            let input: Vec<f32> = (0..h * w * 4)
                .map(|_| rng.below(256) as f32 / 255.0)
                .collect();
            let want = reference(&net, &input);
            assert_eq!(want.len(), 3);
            // Twice: nothing of the first run may show in the second.
            for _ in 0..2 {
                run.run(&mut |y, to| to.copy_from_slice(&input[y * w * 4..][..w * 4]));
            }
            let mut got = Vec::new();
            for (k, want) in want.iter().enumerate() {
                run.read(k, &mut got);
                assert_eq!(got.len(), want.len());
                for (g, r) in got.iter().zip(want) {
                    let far = (*g as f64 - r).abs() / r.abs().max(1.0);
                    assert!(far < 2e-4, "{h} x {w}, output {k}: {g} for {r}");
                }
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
    damage(every_op);
    damage(text_ops);
}

fn damage(make: fn(&mut Rng, usize, usize) -> Writer) {
    let mut rng = Rng(99);
    let writer = make(&mut rng, 16, 16);
    let good = writer.file();
    let words = HEAD / 4 + writer.ops.len() * OP_WORDS + writer.outputs.len();
    let try_it = |file: &[u8]| {
        let Ok(net) = Net::parse(file) else { return 0 };
        let Ok(mut run) = Runner::new(&net) else {
            return 0;
        };
        assert!(run.bytes() < 512 << 20);
        if net.work < 20_000_000 {
            run.run(&mut |_, to| to.fill(0.5));
            run.read(0, &mut Vec::new());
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
            4,
            5,
            6,
            13,
            14,
            15,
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

/// The new ops' packed copies count towards the same limit.
#[test]
fn shared_doubling_weights_are_limited_too() {
    let mut f = Writer::new(1, 1, 1024);
    f.weights = vec![0; 1024 * 1024 * 4 + 1024];
    for _ in 0..20 {
        f.op([12, 0, 0, 1024, 0, 0, 0, 0, 0, 4 * 1024 * 1024]);
    }
    let file = f.file();
    let net = Net::parse(&file).expect("nothing wrong with its sizes");
    assert!(matches!(Runner::new(&net), Err(Error::OutOfMemory)));
}

#[test]
fn outputs_must_be_tensors_an_op_made() {
    for bad in [
        vec![0],
        vec![1, 1],
        vec![99],
        vec![u32::MAX],
        (1..10).collect(),
    ] {
        let mut f = every_op(&mut Rng(3), 16, 16);
        f.outputs = bad;
        assert!(Net::parse(&f.file()).is_err());
    }
}

/// A network of the person network's shape that says 1 where red is.
fn red_person() -> Vec<u8> {
    let mut f = Writer::new(144, 256, 3);
    // 40 (red - 0.5): weights 40, 0, 0 and bias -20.
    f.weights = vec![0x5100, 0, 0, 0xcd00];
    f.op([1, 0, 0, 1, 1, 1, 0, 0, 0, 3]);
    f.op([6, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    f.file()
}

#[test]
fn a_person_mask_covers_the_whole_picture_at_any_shape() {
    let mut p = Person::new(&red_person()).expect("a person network");
    let mut mask = Vec::new();
    for (w, h) in [(640usize, 360usize), (300, 700), (256, 144), (31, 9)] {
        let rgba: Vec<u8> = (0..w * h)
            .flat_map(|i| [if i % w < w / 2 { 255 } else { 0 }, 9, 9, 255])
            .collect();
        p.run(&rgba, w, h, &mut mask).expect("runs");
        assert_eq!(mask.len(), 256 * 144);
        for row in mask.chunks_exact(256) {
            assert!(row[..120].iter().all(|&v| v > 250) && row[136..].iter().all(|&v| v < 5));
        }
    }
    assert_eq!(p.run(&[0; 8], 2, 2, &mut mask), Err(Error::BadInput));
    assert!(matches!(Mesh::new(&red_person()), Err(Error::BadModel(_))));
    assert!(matches!(Press::new(&red_person()), Err(Error::BadModel(_))));
}

/// A full-range network that finds one face in the place at (30, 20) of 48,
/// or as many as there are places when `all`.
fn one_face(all: bool) -> Vec<u8> {
    let mut f = Writer::new(192, 192, 3);
    // Blue is only at the face: score 20 there, -20 elsewhere.
    f.weights = vec![0, 0, 0x4900, if all { 0x4900 } else { 0 }];
    // A box 24 x 36 with its middle 2 right of the place, eyes 8 apart.
    let boxes = [
        0x4000, 0, 0x4e00, 0x5080, 0xc400, 0, 0x4400, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    f.weights.extend(boxes);
    f.weights.resize(f.weights.len() + 16, 0);
    let mut t = 0;
    for _ in 0..2 {
        t = f.op([11, t, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
    let zero = 20;
    f.weights.resize(zero + 48, 0);
    let b = f.op([1, t, 0, 16, 1, 1, 0, 0, zero as u32, 4]);
    let s = f.op([1, t, 0, 1, 1, 1, 0, 0, 0, 3]);
    f.outputs = vec![b, s];
    f.file()
}

#[test]
fn a_face_is_where_the_network_put_it() {
    let mut faces = Faces::default();
    assert!(faces.run(&[0; 4], 1, 1, 0.5).is_err(), "no network yet");
    assert!(
        faces.load_near(&one_face(false)).is_err(),
        "the wrong range"
    );
    faces
        .load_far(&one_face(false))
        .expect("a full-range network");
    // 960 x 540 in a 192 square: 5 pixels to one, 42 rows of black above.
    let (w, h) = (960usize, 540usize);
    let mut rgba = [0u8, 0, 0, 255].repeat(w * h);
    let (px, py) = (30 * 20, 20 * 20 - 210);
    for y in py..py + 20 {
        for x in px..px + 20 {
            rgba[(y * w + x) * 4 + 2] = 255;
        }
    }
    let f = faces.run(&rgba, w, h, 0.5).expect("runs");
    assert_eq!(f.len(), 1);
    let near = |a: f32, b: f32| (a - b).abs() < 0.1;
    assert!(near(f[0].cx, px as f32 + 20.0) && near(f[0].cy, py as f32 + 10.0));
    assert!(near(f[0].w, 120.0) && near(f[0].h, 180.0) && f[0].score > 0.99);
    assert!(near(f[0].points[0].0, px as f32 - 10.0) && near(f[0].square().side, 270.0));
    assert!(faces.run(&rgba, w, h, 1.0).expect("runs").len() <= 1);
    // Every place a face: joined, and never more than the most.
    faces.load_far(&one_face(true)).expect("loads");
    assert!(faces.run(&rgba, w, h, 0.5).expect("runs").len() <= vision::faces::MOST);
}

#[test]
fn a_mesh_lands_on_the_picture_and_says_where_to_look_next() {
    // The same points whatever the picture: a square 64..192 of 256, eyes
    // level, from the bias alone.
    let mut f = Writer::new(256, 256, 3);
    let mut t = 0;
    for _ in 0..8 {
        t = f.op([11, t, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
    let half = |v: f32| -> u16 {
        let b = v.to_bits();
        if v == 0.0 {
            0
        } else {
            (((b >> 23) - 112) << 10 | (b >> 13 & 0x3ff)) as u16
        }
    };
    f.weights = vec![0; 1434 * 3];
    for i in 0..478 {
        let (x, y) = match i {
            33 => (100.0, 100.0),
            263 => (156.0, 100.0),
            _ => (
                64.0 + (i % 2) as f32 * 128.0,
                64.0 + (i / 2 % 2) as f32 * 128.0,
            ),
        };
        f.weights.extend([half(x), half(y), half(16.0)]);
    }
    f.weights.push(half(8.0));
    let points = f.op([1, t, 0, 1434, 1, 1, 0, 0, 0, 1434 * 3]);
    let score = f.op([1, t, 0, 1, 1, 1, 0, 0, 0, 1434 * 4]);
    f.outputs = vec![points, score];
    let mut m = Mesh::new(&f.file()).expect("a mesh network");
    let rgba = vec![90u8; 640 * 480 * 4];
    let sq = Square {
        cx: 300.0,
        cy: 200.0,
        side: 128.0,
        turn: 0.5,
    };
    m.run(&rgba, 640, 480, &sq).expect("runs");
    assert_eq!(m.points.len(), 478);
    let (x, y) = sq.at(100.0 / 256.0, 100.0 / 256.0);
    assert!((m.points[33][0] - x).abs() < 1e-3 && (m.points[33][1] - y).abs() < 1e-3);
    assert!((m.points[0][2] - 8.0).abs() < 1e-3 && m.score > 0.99);
    assert!((m.next.turn - 0.5).abs() < 1e-3 && (m.next.cx - 300.0).abs() < 1e-2);
    for bad in [f32::NAN, 0.0, -3.0, f32::INFINITY] {
        let sq = Square { side: bad, ..sq };
        assert_eq!(m.run(&rgba, 640, 480, &sq), Err(Error::BadInput));
    }
}
