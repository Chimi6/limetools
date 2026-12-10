//! Debugging: one synthetic case by condition seed, printing regions and
//! the runs of the middle line.
use barcode::testkit::*;
use barcode::{Format, Options, decode_luma};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = Format::from_name(&a[1]).unwrap();
    let text = &a[2];
    let module: f32 = a[3].parse().unwrap();
    let blur: f32 = a[4].parse().unwrap();
    let widths = encode(f, text, 2.5).unwrap();
    let total: f32 = widths.iter().sum::<f32>() + 20.0;
    let w = (total * module * 1.25) as usize;
    let h = 300;
    let mut s = Scene::plain(w, h, 128.0);
    s.draw(
        &widths,
        &Placement {
            cx: w as f32 / 2.0,
            cy: 150.0,
            module,
            height: 100.0,
            ..Placement::default()
        },
    );
    s.blur(blur * module);
    let g = s.to_gray();
    println!("regions {:?}", debug_regions(&g, w, h));
    let runs = debug_line(&g, w, h, 0.5, 150.0, w as f32 - 0.5, 150.0);
    println!(
        "runs/module {:?}",
        runs.iter()
            .map(|r| (r / module * 100.0).round() / 100.0)
            .collect::<Vec<_>>()
    );
    println!("want {:?}", widths);
    println!("{:?}", decode_luma(&g, w, h, &Options::default()));
}
