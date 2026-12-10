//! Debugging: runs along row `y` of a PGM, scaled by `unit`.
use barcode::testkit::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&a[1]).unwrap();
    let (w, h, g) = read_pgm(&bytes).unwrap();
    let y: f32 = a[2].parse().unwrap();
    let unit: f32 = a.get(3).map(|s| s.parse().unwrap()).unwrap_or(1.0);
    println!("regions {:?}", debug_regions(&g, w, h));
    let runs = debug_line(&g, w, h, 0.5, y, w as f32 - 0.5, y);
    println!(
        "{} runs: {:?}",
        runs.len(),
        runs.iter()
            .map(|r| (r / unit * 100.0).round() / 100.0)
            .collect::<Vec<_>>()
    );
    println!("decoded {:?}", debug_decode(&runs));
}
