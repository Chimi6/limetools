//! Prints a GIF's structure (size, loop count, and every frame's rectangle,
//! delay, disposal and palette), and with `--raw out.rgba` writes the
//! composited frames. Test-time only.
//!
//! ```text
//! gifdecode <file.gif> [--raw out.rgba]
//! ```

use imagefx::testkit::decode_gif;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: gifdecode <file.gif> [--raw out.rgba]");
        std::process::exit(2);
    };
    let bytes = std::fs::read(path).expect("read");
    let d = decode_gif(&bytes).expect("not a GIF this decoder reads");
    let total: u32 = d.frames.iter().map(|f| f.delay_cs as u32).sum();
    println!(
        "{}x{}, {} frames, {} cs, repeat {:?}, global palette {} colours, {} bytes",
        d.width,
        d.height,
        d.frames.len(),
        total,
        d.repeat,
        d.global_palette.as_ref().map_or(0, Vec::len),
        bytes.len()
    );
    for (i, f) in d.frames.iter().enumerate() {
        println!(
            "  {i:4}: rect {:?} delay {} disposal {} transparent {:?}{}",
            f.rect,
            f.delay_cs,
            f.disposal,
            f.transparent,
            if f.has_local_palette {
                " local palette"
            } else {
                ""
            }
        );
    }
    if let Some(i) = args.iter().position(|a| a == "--raw") {
        let raw: Vec<u8> = d
            .frames
            .iter()
            .flat_map(|f| f.rgba.iter().copied())
            .collect();
        std::fs::write(&args[i + 1], raw).expect("write");
    }
}
