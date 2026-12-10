//! Runs a model on a raw normalised input and compares it with a reference
//! output (for example onnxruntime's), printing the time per run.
//!
//! cargo run --release -p limetools-matte --example infer -- \
//!     model.matte input.f32 [reference.f32] [--threads N] [--winograd 0|2|4] [--runs N]
//!
//! `input.f32` is `[3][S][S]` little-endian float32 (S from the file size);
//! the reference is the model's `[S][S]` output.

use std::time::Instant;

fn read_f32(path: &str) -> Vec<f32> {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    b.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut pos = Vec::new();
    let mut threads = 1;
    let mut winograd = 4;
    let mut runs = 1;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--threads" => {
                threads = args[i + 1].parse().unwrap();
                i += 1;
            }
            "--winograd" => {
                winograd = args[i + 1].parse().unwrap();
                i += 1;
            }
            "--runs" => {
                runs = args[i + 1].parse().unwrap();
                i += 1;
            }
            a => pos.push(a.to_string()),
        }
        i += 1;
    }
    let model = matte::Model::parse(std::fs::read(&pos[0]).unwrap()).unwrap();
    let input = read_f32(&pos[1]);
    let s = ((input.len() / 3) as f64).sqrt() as usize;
    let mut session = matte::Session::new(model, threads);
    session.set_winograd(winograd);
    let mut out = Vec::new();
    for r in 0..runs {
        let t = Instant::now();
        let (o, _, _) = session.infer_nchw(&input, s, s, &mut |_, _| true).unwrap();
        println!(
            "run {r}: {:.0} ms ({} threads)",
            t.elapsed().as_secs_f64() * 1e3,
            threads
        );
        out = o;
    }
    println!("arena {:.1} MB", session.arena_bytes() as f64 / 1e6);
    {
        let p = session.plan(s, s).unwrap();
        println!(
            "tensors {:.1} MB, packed weights {:.1} MB, scratch {:.2} MB per thread",
            p.tensors_len as f64 * 4e-6,
            p.packed_len as f64 * 4e-6,
            p.scratch_len as f64 * 4e-6
        );
    }
    // The cost of packing every layer's weights (what each run pays).
    {
        use matte::format::Op;
        use matte::kernels::{ConvMethod, Geom, conv_method, gemm, winograd};
        let model = session.model();
        let pool = matte::pool::Pool::new(threads);
        let mut buf = vec![0f32; 40 << 20];
        let t = Instant::now();
        for op in &model.ops {
            if let Op::Conv {
                cin,
                cout,
                k,
                stride,
                dilation,
                pad,
                relu,
                w,
                b,
                ..
            } = *op
            {
                let g = Geom {
                    cin,
                    cout,
                    k,
                    stride,
                    dilation,
                    pad,
                    relu,
                };
                let per = cin * k * k;
                let weights = |co: usize, row: &mut [f32]| model.weights_into(w + co * per, row);
                let bias = |row: &mut [f32]| match b {
                    Some(b) => model.weights_into(b, row),
                    None => row.fill(0.0),
                };
                match conv_method(cin, cout, k, stride, dilation, winograd) {
                    ConvMethod::Gemm => gemm::pack_gemm(&pool, &g, &weights, &bias, &mut buf),
                    ConvMethod::Dot => gemm::pack_dot(&g, &weights, &bias, &mut buf),
                    ConvMethod::Winograd(m) => {
                        winograd::pack(&pool, m, &g, &weights, &bias, &mut buf)
                    }
                }
            }
        }
        println!(
            "packing all weights: {:.0} ms",
            t.elapsed().as_secs_f64() * 1e3
        );
        let t = Instant::now();
        let mut row = vec![0f32; 1 << 16];
        let n = model.parameters();
        let mut at = 0;
        while at < n {
            let len = (n - at).min(row.len());
            model.weights_into(at, &mut row[..len]);
            at += len;
        }
        println!(
            "converting all weights fp16 -> f32: {:.0} ms ({})",
            t.elapsed().as_secs_f64() * 1e3,
            row[7]
        );
    }
    if let Some(r) = pos.get(2) {
        let want = read_f32(r);
        assert_eq!(want.len(), out.len());
        let mut max = 0f32;
        let mut sum = 0f64;
        let (mut inter, mut uni) = (0usize, 0usize);
        for (a, b) in out.iter().zip(&want) {
            let d = (a - b).abs();
            max = max.max(d);
            sum += d as f64;
            let (pa, pb) = (*a > 0.5, *b > 0.5);
            inter += (pa && pb) as usize;
            uni += (pa || pb) as usize;
        }
        println!(
            "vs reference: max {:.3e} mean {:.3e} IoU@0.5 {:.6}",
            max,
            sum / out.len() as f64,
            inter as f64 / uni.max(1) as f64
        );
    }
}
