//! Runs a network on raw numbers, to compare it with the original:
//! `net <network.ltnet> <height> <width> <input> <output>`, both files
//! float32, rows of pixels of channels. Prints the time of a run.
use std::time::Instant;
use vision::{Net, Runner};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [file, h, w, input, output] = &args[..] else {
        return Err("usage: net <network.ltnet> <height> <width> <input> <output>".into());
    };
    let (file, h, w) = (std::fs::read(file)?, h.parse()?, w.parse()?);
    let mut run = Runner::new(&Net::parse(&file)?)?;
    let net = Net::sized(&file, Some((h, w)))?;
    run.resize(&net)?;
    let c = net.shapes[0].c;
    let numbers: Vec<f32> = std::fs::read(input)?
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    assert_eq!(numbers.len(), h * w * c, "the input's size");
    let mut best = f64::MAX;
    for _ in 0..5 {
        let at = Instant::now();
        run.run(&mut |y, to| to.copy_from_slice(&numbers[y * w * c..][..w * c]));
        best = best.min(at.elapsed().as_secs_f64());
    }
    let mut out = Vec::new();
    run.read(0, &mut out);
    let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(output, bytes)?;
    println!(
        "{:.1} ms, {} M multiply-adds, {} MB held",
        best * 1e3,
        net.work / 1_000_000,
        run.bytes() / 1_000_000
    );
    Ok(())
}
