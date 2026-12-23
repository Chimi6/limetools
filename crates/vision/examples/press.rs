//! `press model.ltnet picture.rgba width height x y mask.gray`: the mask of
//! the thing at (x, y) in raw RGBA pixels, 512 x 512 bytes, and the time.

use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [model, rgba, w, h, x, y, out] = &a[..] else {
        return Err("press model.ltnet picture.rgba width height x y mask.gray".into());
    };
    let mut press = vision::Press::new(&std::fs::read(model)?)?;
    press.picture(&std::fs::read(rgba)?, w.parse()?, h.parse()?)?;
    let mut mask = Vec::new();
    for _ in 0..3 {
        let t = Instant::now();
        mask = press.at(x.parse()?, y.parse()?)?;
        eprintln!("{:?}, {} MB held", t.elapsed(), press.bytes() >> 20);
    }
    Ok(std::fs::write(out, mask)?)
}
