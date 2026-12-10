# barcode

A one-dimensional barcode decoder written from scratch in Rust: EAN-13,
EAN-8, UPC-A, UPC-E, Code 128 (with GS1-128), Code 39, ITF (Interleaved 2
of 5, ITF-14 included) and Codabar, from 8-bit RGBA or grayscale pixels, at
any angle, upside down, several to an image. `no_std` (with `alloc`), no
dependencies, no `unsafe`. As WebAssembly it is 70 KB (29 KB gzipped) and
reads a 1280x720 camera frame in 3 to 7 ms; `wasm/barcode/README.md` has
the browser API.

```rust
use barcode::{Decoder, Options, Format, Formats};

let mut decoder = Decoder::new(); // keeps its buffers between frames
let found = decoder.decode_rgba(&rgba, width, height, &Options::default());
for code in &found {
    println!("{} {} at {:?} ({} lines)", code.format.name(), code.text, code.bbox(), code.lines);
}
// Only some formats, and the still-image mode:
let options = Options { formats: [Format::Ean13, Format::UpcA].into_iter().collect(), try_harder: true };
```

## How it reads

1. **Luma.** RGBA to 8-bit luma (BT.601 weights in fixed point), once.
2. **Where and at what angle.** The image is cut into tiles of 8 by 8
   gradient samples (one sample every pixel up to about 0.25 megapixels,
   sparser above, so the cost stays flat). Each tile's structure tensor
   (sums of gx², gy², gx·gy) gives its edge energy and how coherent its
   gradient direction is. A barcode's tiles have strong gradients that all
   point across the bars; text, texture and noise point every way.
   Neighbouring coherent tiles whose directions agree within 15 degrees are
   joined, and each group is a candidate with a reading direction, a
   centre, a length and a height. This is the step that makes rotation
   free: lines are read along each code's own direction rather than at a
   few fixed angles.
3. **Lines.** Each candidate gets up to 24 parallel lines along its
   direction, reaching well past its ends for the quiet zones. A line is
   sampled every pixel by bilinear interpolation, each point the mean of
   three samples taken across the line (along the bars), which lowers noise
   and, from their second difference, measures it. When the candidates read
   nothing, lines at fixed angles cover the whole image (0 and 90 degrees;
   eight angles with `try_harder`).
4. **Edges.** A zigzag with a threshold that varies along the line finds
   the light and dark extremes: a swing becomes a bar or a space only if it
   exceeds four times the line's noise and a tenth of the contrast nearby.
   This is 1D persistence, an adaptive binarisation per edge rather than per
   image, so it follows uneven lighting and keeps faint bars beside strong
   ones. Each edge is put, to a fraction of a pixel, where the profile
   crosses halfway between the light and dark envelopes around it (kept
   inside its own step), which keeps blurred narrow elements near their true
   widths. A line that reads nothing is read again with the threshold at
   three tenths of the contrast, which drops specks and scratches across
   wide elements. A line that runs off the picture's edge counts the edge as
   quiet zone, so codes cropped tight still read.
5. **Symbols.** Every symbology tries every bar of the line, in both
   directions (upside-down codes read backwards):
   - EAN/UPC and Code 128 match each digit or symbol on its own scale (so
     perspective, where modules grow along the code, does not matter) by a
     cost that weighs the edge-to-similar-edge distances (a bar and the
     space beside it) twice the single elements: those distances do not
     change when print gain or blur widens every bar. EAN/UPC digits are
     matched against both parities and refused where the wrong parity
     stands (a code read backwards, or a misread), and are read twice: as
     measured, then with the print gain the guard bars show taken out (bars
     30 to 60 percent too thin or too thick are common in photos). A symbol
     with two digits whose second-best pattern is close is refused: blur
     makes 1/7 and 2/8 alike and two such swaps can pass the check digit.
   - Code 39, Codabar and ITF classify narrow and wide elements with bars
     and spaces apart, so print gain cannot turn a narrow bar wide; each
     character on its own, so the wide ratio may be anything from 2 to 3
     and drift along the code.
   - Check digits: EAN/UPC and Code 128 always. Code 39, ITF and Codabar
     have none that is mandatory, so they need two scan lines that agree.
6. **Merging.** Reads of the same text in the same place are one result;
   its `lines` count says how many lines agreed, and its corners come from
   the outermost two. Two different reads in one place are a misread and a
   good read: the one fewer lines agree on is dropped. Two copies of one
   code in different places stay two results.

## Decode rates

### Synthetic camera-like images

Each cell is 40 images (`examples/rates.rs`; the scenes come from the test
kit's renderer: the code drawn with 4x4 supersampling onto a background,
then blurred, lit and made noisy; seeds fixed). Random texts; modules 2 to
4 px unless stated; wide-to-narrow ratios 2.2 to 3; heights 25 to 50% of
the length; small random tilts unless rotated. Default options (the
live-camera mode).

| condition | ean_13 | ean_8 | upc_a | upc_e | code_128 | code_39 | itf | codabar | all |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| clean, 2-4 px modules | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| any rotation | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| small: 1.5 px modules | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| blur σ = 0.5 module | 100% | 98% | 98% | 100% | 100% | 100% | 98% | 100% | 99% |
| blur σ = 0.6 module | 75% | 60% | 48% | 82% | 100% | 92% | 100% | 98% | 82% |
| noise σ = 20 | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| low contrast (40 levels) + noise 3 | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| uneven light (80% falloff) | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| perspective (35%) | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| print gain (+0.35 module) | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| photo-like (all of the above, milder) | 98% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |

3,520 images, 3,458 read (98.2%), 5 wrong results reported (all at blur of
half a module or more, where an 8 printed blurred reads as a 2 on every
line). With `try_harder`: 98.5%, 6 wrong.

Blur of 0.6 module is the limit: at that blur a run of one-module bars and
spaces keeps under a tenth of its contrast (a Gaussian of σ attenuates a
two-module period by exp(-2π²σ²/4)), so the guards themselves fade.
Code 128 and ITF hold up best there because their narrowest patterns are
rarer.

The CI job `rates` runs this table at 20 images a cell and fails below 95%
read or above 5 wrong.

### Against zxing-cpp

`bench/compare.py` runs zxing-cpp 3.2.2 (its Python package, a test-time
reference only: never a dependency, never shipped) on the same images. Our
fast mode is the default (`try_harder` off); zxing-cpp's fast mode is
`try_rotate`, `try_downscale` and `try_invert` off; its default turns them
on. Times are per image on the same machine (ours native Rust through a
subprocess that times only the decode; zxing-cpp's through its Python
binding timing only the call).

The synthetic set above (3,520 images):

| condition | limetools | limetools try_harder | zxing-cpp fast | zxing-cpp default |
|---|--:|--:|--:|--:|
| clean, 2-4 px modules | 100% | 100% | 97% | 97% |
| any rotation | 100% | 100% | 27% | 51% |
| small: 1.5 px modules | 100% | 100% | 89% | 89% |
| blur σ = 0.5 module | 99% | 99% | 29% | 29% |
| blur σ = 0.6 module | 82% | 84% | 16% | 17% |
| noise σ = 20 | 100% | 100% | 12% | 26% |
| low contrast (40 levels) + noise 3 | 100% | 100% | 78% | 80% |
| uneven light (80% falloff) | 100% | 100% | 92% | 92% |
| perspective (35%) | 100% | 100% | 61% | 61% |
| print gain (+0.35 module) | 100% | 100% | 58% | 59% |
| photo-like (all of the above, milder) | 100% | 100% | 24% | 46% |
| **all** | **98.2%** | **98.5%** | **53.0%** | **58.7%** |
| wrong results | 5 | 6 | 28 | 57 |
| median time per image | 1.26 ms | 6.94 ms | 0.40 ms | 0.98 ms |

This set was built while developing this decoder, so read it as a measure
of the conditions, not a neutral contest: the real photographs below are
the fairer test.

zxing-cpp's own sample photographs of these eight formats (95 images in 13
folders of its `test/samples`, Apache-2.0, fetched by the script at test
time and never committed; the add-on (`-ext`) folders are left out since
add-ons are not read yet):

| folder | limetools | limetools try_harder | zxing-cpp fast | zxing-cpp default |
|---|--:|--:|--:|--:|
| codabar-1 | 100% | 100% | 100% | 100% |
| codabar-2 | 100% | 100% | 100% | 100% |
| code128-1 | 100% | 100% | 100% | 100% |
| code128-2 | 93% | 100% | 100% | 100% |
| code39-1 | 100% | 100% | 100% | 100% |
| code39-2 | 100% | 100% | 100% | 100% |
| ean13-1 | 100% | 100% | 100% | 100% |
| ean13-2 | 75% | 75% | 75% | 100% |
| ean8-1 | 100% | 100% | 100% | 100% |
| itf-1 | 67% | 67% | 100% | 100% |
| upca-1 | 100% | 100% | 100% | 100% |
| upca-2 | 100% | 100% | 100% | 100% |
| upce-1 | 100% | 100% | 100% | 100% |
| **all** | **94.7%** | **95.8%** | **98.9%** | **100%** |
| wrong results | 0 | 0 | 0 | 1 |
| median time per image | 0.94 ms | 5.04 ms | 0.20 ms | 0.37 ms |

What zxing-cpp reads and this does not: three ITF test images that are 4
and 13 pixels tall, or hold a 4-digit code (ITF needs two agreeing lines
here and at least 6 digits, against misreads of partial ITF codes), a
bottle label wrapped round its curve, and one Code 128 in fast mode. And
zxing-cpp is three to five times faster per image. On the hard conditions
(rotation, blur, noise, perspective, print gain) this decoder reads far
more; the next work is in `docs/ROADMAP.md`.

### Fixtures

`tests/fixtures` holds ten photo-like scenes (written by
`examples/fixtures.rs`: cluttered backgrounds, perspective, blur, uneven
light, noise; one per format, one with three codes, one with none) and
`expected.tsv`. They are synthetic: no photographs are committed, since
none could be found that are clearly free to redistribute; zxing-cpp's
real photographs are used only through `bench/compare.py` as above.
`tests/fixtures.rs` requires exactly the expected codes from each, in both
modes, and the WebAssembly smoke test reads them through the module.

## Speed

1280x720 frames (`examples/speed.rs`: cluttered scenes with one code at a
random angle and distance, no code, or four codes), mean of 20 frames, best
of three runs each, on a desktop x86_64 with other work running. Times
include RGBA to luma.

| frame | options | native (ms) | WebAssembly in node 22 (ms) | codes read |
|---|---|--:|--:|--:|
| one code | default | 2.9 | 3.4 | 19/20 |
| one code | try_harder | 20.4 | 25.0 | 20/20 |
| no code | default | 4.2 | 5.9 | 0 |
| no code | try_harder | 19.0 | 23.8 | 0 |
| four codes | default | 4.9 | 6.8 | 79/80 |
| four codes | try_harder | 22.1 | 28.3 | 79/80 |

The target was 30 ms a frame in the browser; the default mode takes 3 to
7. A frame with no code costs more than one with a code because every
candidate region (shelf edges, text, texture) is read before giving up.

## Limits (0.1.0)

- No EAN-2/EAN-5 add-ons, Code 93, GS1 DataBar, or 2D codes yet; Code 39
  Full ASCII and check characters are not applied (the raw text is
  returned).
- ITF needs at least 6 digits and two agreeing scan lines.
- Blur past about 0.6 module of standard deviation, and codes on strongly
  curved surfaces, read poorly.
- Light bars on a dark background (inverted codes) are not tried.

## Testing

```
cargo test -p limetools-barcode                    # unit, synthetic round trips, fixtures
cargo run --release -p limetools-barcode --features testkit --example rates     # the table above
cargo run --release -p limetools-barcode --features testkit --example speed     # the speed table
cargo run --release -p limetools-barcode --features testkit --example fixtures  # rewrite tests/fixtures
```

The `testkit` feature (never in the shipped module) holds an encoder for
every format and the scene renderer. The encoder shares the decoder's
symbol tables, so on its own it could not catch a wrong table entry;
`bench/compare.py` decodes its images with zxing-cpp too, which is the
independent check: zxing-cpp read 310 of the 320 clean images, at least
34 of 40 of every format.

## Credits

Written from scratch; these projects were studied for their approaches,
and none of their code is used:

- **ZXing** (Apache-2.0) and **zxing-cpp** (Apache-2.0): the row-scanning
  structure of a 1D reader, matching digits by pattern variance, UPC-E
  expansion, and the idea of requiring several rows to agree for
  symbologies without a check character. zxing-cpp's sample photographs
  are the real-photo benchmark above.
- **ZBar** (LGPL-2.1): decoding from edge-to-similar-edge distances rather
  than single widths, and finding edges from the signal's swings with an
  adaptive threshold instead of binarising the image.
- **QuaggaJS / quagga2** (MIT): locating barcodes and their orientation
  from patch statistics before scanning; here a structure tensor per tile
  instead of a histogram of edge angles.
- The symbology standards (ISO/IEC 15420 for EAN/UPC, 15417 for Code 128,
  16388 for Code 39, 16390 for ITF, and AIM's Codabar specification) for
  the symbol tables, which are facts of the symbologies.
- Heckbert's 1989 derivation of the square-to-quadrilateral projective map,
  used by the test kit's renderer for perspective.

What this decoder does differently from those: it locates first and reads
along each code's own angle (any rotation at no extra cost, where ZXing
tries a few fixed rotations); it thresholds per edge between local
envelopes rather than per image; it corrects print gain from the guard
bars and classifies bars and spaces apart; it refuses EAN symbols with two
doubtful digits; and it reads a line a second time with a stricter
threshold when the first reading finds nothing.
