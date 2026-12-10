//! Native throughput of each algorithm, and of all of them in one pass:
//!   cargo run --release -p limetools-hash --example speed [-- MB]
//! The WebAssembly numbers (what a browser sees) come from
//! `wasm/hash/bench.mjs`.

use hash::{Algorithm, Hasher, Hashers};
use std::time::Instant;

fn main() {
    let mb: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(64);
    let data: Vec<u8> = (0..mb << 20)
        .map(|i| (i as u32).wrapping_mul(2_654_435_761) as u8)
        .collect();
    let chunk = 1 << 20;
    let mbps = |secs: f64| mb as f64 / secs;
    println!("| algorithm | MB/s (native, {mb} MB, 1 MiB updates) |");
    println!("|---|--:|");
    for a in Algorithm::ALL {
        let mut best = f64::MAX;
        for _ in 0..3 {
            let t = Instant::now();
            let mut h = Hasher::new(a);
            for c in data.chunks(chunk) {
                h.update(c);
            }
            std::hint::black_box(h.finish());
            best = best.min(t.elapsed().as_secs_f64());
        }
        println!("| {} | {:.0} |", a.name(), mbps(best));
    }
    let mut best = f64::MAX;
    for _ in 0..3 {
        let t = Instant::now();
        let mut h = Hashers::new(&[
            Algorithm::Md5,
            Algorithm::Sha1,
            Algorithm::Sha256,
            Algorithm::Sha384,
            Algorithm::Sha512,
        ]);
        for c in data.chunks(chunk) {
            h.update(c);
        }
        std::hint::black_box(h.finish());
        best = best.min(t.elapsed().as_secs_f64());
    }
    println!(
        "| md5+sha1+sha256+sha384+sha512, one pass | {:.0} |",
        mbps(best)
    );
}
