//! Reads pages: `text <text-find.ltnet> <text-read.ltnet> <page.rgba>...`,
//! each file two little-endian u32 (width, height) and the pixels. A line of
//! output a page, tab-separated: file, ms to find, ms to read, sureness,
//! sideways; then a line a word: line number, apart, sureness, cx, cy, w, h,
//! turn, text.
use std::time::Instant;
use vision::Text;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut text = Text::new(&std::fs::read(&args[0])?, &std::fs::read(&args[1])?)?;
    for page in &args[2..] {
        let file = std::fs::read(page)?;
        let side = |i: usize| u32::from_le_bytes([file[i], file[i + 1], file[i + 2], file[i + 3]]);
        let (w, h, rgba) = (side(0) as usize, side(4) as usize, &file[8..]);
        let at = Instant::now();
        text.start(rgba, w, h)?;
        let found = at.elapsed();
        while text.step(rgba, w, h)? {}
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
        let (a, b) = (ms(found), ms(at.elapsed() - found));
        println!(
            "#\t{page}\t{a:.0}\t{b:.0}\t{:.4}\t{}",
            text.sure(),
            text.sideways()
        );
        for (i, line) in text.finish(0.0).iter().enumerate() {
            for x in &line.words {
                let p = x.place;
                println!(
                    "{i}\t{}\t{:.4}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{:.4}\t{}",
                    line.apart, x.sure, p.cx, p.cy, p.w, p.h, p.turn, x.text
                );
            }
        }
    }
    Ok(())
}
