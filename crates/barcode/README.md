# barcode

A barcode and QR code decoder and encoder written from scratch in Rust.
It reads QR codes
(versions 1 to 40, every error correction level, numeric, alphanumeric,
byte, Kanji and ECI segments, structured append, mirrored and light-on-dark
symbols) and the one-dimensional EAN-13, EAN-8, UPC-A, UPC-E, Code 128
(with GS1-128), Code 39, ITF (Interleaved 2 of 5, ITF-14 included) and
Codabar, from 8-bit RGBA or grayscale pixels, at any angle, several to an
image, all from one call. `no_std` (with `alloc`), no dependencies, no
`unsafe`. As WebAssembly it is 123 KB (53 KB gzipped) and reads a 1280x720
camera frame, 1D and QR together, in 10 to 14 ms; `wasm/barcode/README.md`
has the browser API.

It writes the same formats (`barcode::encode`, feature `encode`, on by
default): QR codes at any version and level from text, in the fewest bits
any mix of numeric, alphanumeric, byte and Kanji segments takes, with
every module labelled (finder, alignment, timing, ...) for renderers; and
the 1D formats as bar and space widths in modules, Code 128 in the fewest
symbol characters. As WebAssembly the QR encoder alone is 24.7 KB (11.9 KB
gzipped) and makes a symbol 5 to 18 times faster than qrcode-generator or
Nayuki's generator ("How it writes codes" below).

```rust
use barcode::{Decoder, Options, Format, Formats};

let mut decoder = Decoder::new(); // keeps its buffers between frames
let found = decoder.decode_rgba(&rgba, width, height, &Options::default());
for code in &found {
    println!("{} {} at {:?} ({} lines)", code.format.name(), code.text, code.bbox(), code.lines);
    if let Some(qr) = &code.qr {
        println!("QR version {} level {} (mirrored {}, inverted {})", qr.version, qr.ec, qr.mirrored, qr.inverted);
    }
}
// Only some formats, and the still-image mode:
let options = Options { formats: [Format::Ean13, Format::UpcA].into_iter().collect(), try_harder: true };

// Writing:
use barcode::{Ec, encode::{encode_qr, encode_linear, QrOptions, LinearOptions, Kind}};
let qr = encode_qr("https://limekit.net", &QrOptions { ec: Ec::M, ..Default::default() })?;
for row in 0..qr.size {
    for col in 0..qr.size {
        let (dark, finder) = (qr.is_dark(row, col), qr.kind(row, col) == Kind::Finder);
    }
}
let ean = encode_linear(Format::Ean13, b"400638133393", &LinearOptions::default())?;
assert_eq!(ean.text, "4006381333931"); // ean.widths: [1.0, 1.0, 1.0, 3.0, 2.0, ...]
```

## How it reads 1D codes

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
   quiet zone, so codes cropped tight still read. A line that reads nothing
   is also read with light and dark swapped, for codes printed light on
   dark (dark packaging, a phone screen in dark mode).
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

## How it reads QR codes

The same luma image, then (`src/qr`):

1. **A threshold per block.** Blocks of 8 by 8 pixels take their mean as
   their level, or, when flat, half their darkest pixel raised to their
   neighbours' level (so the inside of a large dark module stays dark); a
   block's threshold is the mean level of the 5 by 5 blocks around it, a
   window that follows shadows and glare. The image is cut at it for the
   finder search, and the thresholds are kept for sampling. A block counts
   as flat below 12 grey levels of range or three times the image's noise
   (measured from second differences), so noise alone is not cut into
   speckle.
2. **Finder patterns.** Rows are scanned for five runs in the proportions
   1:1:3:1:1, in both polarities at once (dark-light-dark for printed
   codes, the reverse for light-on-dark ones). The test is on the distances
   between like edges (a ring and the gap beside it, 2-4-4-2 modules),
   which blur and print gain leave alone, as the 1D decoders do. A hit is
   checked down its column and along either diagonal (a pattern sheared by
   perspective passes one of them), and its centre refined.
3. **Their outlines.** From each finder's centre, 64 rays find the ring's
   outer edge to a fraction of a pixel (where the grey level crosses the
   interpolated threshold); the four-fold harmonic of the radius gives the
   corners' directions, each side is fitted as a line, and the sides are
   intersected. The outline carries the finder's own perspective, which
   its centre does not; a round finder (designer codes) is recognised and
   used by its centre alone.
4. **Which three make a symbol.** Every triple of same-polarity finders of
   similar module size; the corner finder is the one whose own sides point
   at the other two (the longest-side rule, which ZXing uses, picks the
   wrong one under strong perspective). The size is read before anything
   else: version information (versions 7 and up) straight from beside the
   top-right and bottom-left finders in their own frames; else the dark
   modules counted along both timing patterns, between the finders'
   outlines (quirc's idea); else estimated from the spacing, with its
   neighbours as fallbacks.
5. **The map.** A homography from module coordinates to pixels, fitted by
   weighted least squares (Hartley-normalised) to every point whose module
   coordinates are known: three finder centres and twelve outline corners,
   with outliers over a module dropped. A cheap test then reads the timing
   patterns near the finders under this map, and a triple that is not a
   symbol stops there. Alignment patterns are then searched where the map
   puts them, nearest the finders first, each by matching its 25 modules
   against the threshold over a 5 by 5 module window and refining to an
   eighth of a module; each one found joins the fit, and once two are
   found, each next one is predicted from a fit weighted to the points
   near it, which follows a bent page. For version 7 and up with four or
   more alignment patterns, every cell between alignment rows and columns
   is sampled through its own locally weighted fit (zxing-cpp samples
   large symbols by pieces too), so a curved or wrinkled symbol reads.
6. **Sampling.** Each module's centre is sampled bilinearly and compared
   with a threshold of the symbol's own: the midpoint of the dark and
   light samples within two modules, so it scales with the module size and
   follows light across the symbol. How far a sample is from it is kept as
   the module's confidence.
7. **Reading.** Format information from both copies (the nearest of the 32
   BCH codes, within 3 bits), the data modules unmasked and read in
   placement order, deinterleaved into blocks, and each block corrected by
   Reed-Solomon over GF(256) (Berlekamp-Massey from the erasure locator,
   Chien search, Forney). A block that errors alone cannot correct is tried
   again with its least confident codewords as erasures, which corrects a
   little past the error-only limit when the doubtful modules are the wrong
   ones; the standard's misdecode reserve for the smallest symbols is kept
   for those passes. A grid that does not read is read again transposed,
   for mirrored symbols.
8. **Data.** Numeric, alphanumeric, byte, Kanji, ECI, FNC1 (GS1, with `%`
   as GS) and structured append. The module does not carry character set
   tables: `QrInfo::chunks` says which set each run of bytes is in, by the
   label `TextDecoder` takes (`shift_jis` for Kanji, the ECI's set, and for
   byte segments without an ECI: UTF-8 if they are valid UTF-8, Shift JIS
   if they look like it, else ISO-8859-1). `text` is exact for UTF-8 and
   ISO-8859-1; the JavaScript loader decodes the other sets.

## Decode rates: QR codes

### Synthetic camera-like images

`examples/qr_rates.rs`, 40 images a condition, seeds fixed. Each symbol
comes from the test kit's encoder (`testkit::qr`, written from the standard
alongside the decoder and checked against zxing-cpp and another encoder at
test time): a random version in the condition's range, a random level, and
random content (a URL, digits, alphanumerics, UTF-8 with and without ECI,
Kanji, or structured append with digits and letters), drawn with 3x3
supersampling and perspective, then blurred, lit and made noisy. An image
counts when every symbol in it reads with the right bytes. Default options.

| condition | read | wrong |
|---|--:|--:|
| clean, versions 1-10 | 100% | 0 |
| large, versions 11-40 | 100% | 0 |
| any rotation | 100% | 0 |
| small: 1.6-2 px modules | 100% | 0 |
| blur σ = 0.4 module | 100% | 0 |
| blur σ = 0.6 module | 0% | 0 |
| noise σ = 20 | 95% | 0 |
| low contrast (40 levels) + noise 3 | 98% | 0 |
| uneven light + glare | 95% | 0 |
| perspective (25-40% tilt) | 82% | 0 |
| damage to the correction limit | 100% | 0 |
| inverted (light on dark) | 100% | 0 |
| mirrored | 100% | 0 |
| two symbols | 100% | 0 |
| photo-like (all of the above, milder) | 95% | 0 |

600 images, 546 read (91.0%), no wrong result; 2.6 ms an image on
average (native). `try_harder` reads the same 546 in 7.4 ms: for QR the
default already looks everywhere.

Blur of 0.6 module is past what any of the decoders below reads: at that
blur a checkerboard of single modules keeps under a tenth of its contrast.
The CI job `rates` runs this table at 20 images a condition and fails
below 88% read or on any wrong result.

### Against zxing-cpp, quirc and qr-scanner

`bench/compare.py qr-synthetic` and `qr-samples` run, on the same images:
zxing-cpp 3.2.2 (Python package; fast mode with `try_rotate`,
`try_downscale` and `try_invert` off, and its default mode with them on),
quirc (the current master, built from a fresh clone with `cc` and a small
driver, `bench/quirc_pgm.c`, which retries mirrored codes as quirc's own
tools do), and qr-scanner 1.4.2 (the JavaScript reader LimeKit used before
this, a fork of jsQR; its worker code run under node by
`bench/qr_scanner.mjs`, in its default "original" mode and in "both",
which also tries the inverted image). None of them is a dependency or
shipped. Times are per image on one machine: ours native through a
subprocess timing only the decode, zxing-cpp through Python timing only
the call, quirc in C, qr-scanner in node (V8).

The synthetic set above:

| set | limetools | limetools try_harder | zxing-cpp fast | zxing-cpp default | quirc | qr-scanner | qr-scanner both |
|---|--:|--:|--:|--:|--:|--:|--:|
| clean, versions 1-10 (40) | 100% | 100% | 100% | 100% | 68% | 98% | 98% |
| large, versions 11-40 (40) | 100% | 100% | 100% | 100% | 12% | 10% | 10% |
| any rotation (40) | 100% | 100% | 100% | 100% | 32% | 68% | 68% |
| small: 1.6-2 px modules (40) | 100% | 100% | 95% | 95% | 2% | 48% | 48% |
| blur σ = 0.4 module (40) | 100% | 100% | 100% | 100% | 5% | 55% | 55% |
| blur σ = 0.6 module (40) | 0% | 0% | 0% | 0% | 0% | 0% | 0% |
| noise σ = 20 (40) | 95% | 95% | 100% | 100% | 18% | 5% | 5% |
| low contrast (40 levels) + noise 3 (40) | 98% | 98% | 98% | 98% | 25% | 0% | 0% |
| uneven light + glare (40) | 95% | 95% | 92% | 92% | 8% | 78% | 78% |
| perspective (25-40% tilt) (40) | 82% | 82% | 45% | 45% | 5% | 5% | 5% |
| damage to the correction limit (40) | 100% | 100% | 100% | 100% | 5% | 40% | 40% |
| inverted (light on dark) (40) | 100% | 100% | 0% | 98% | 0% | 0% | 95% |
| mirrored (40) | 100% | 100% | 95% | 95% | 38% | 72% | 72% |
| two symbols (40) | 100% | 100% | 100% | 100% | 15% | 0% | 0% |
| photo-like (all of the above, milder) (40) | 95% | 95% | 88% | 88% | 18% | 10% | 10% |
| **all** | **91.0%** | **91.0%** | **80.8%** | **87.3%** | **16.7%** | **32.5%** | **38.8%** |
| wrong results | 0 | 0 | 0 | 0 | 18 | 0 | 0 |
| median time per image | 1.87 ms | 5.04 ms | 0.13 ms | 0.19 ms | 0.59 ms | 4.36 ms | 6.46 ms |

zxing-cpp's own QR sample photographs (136 images in `test/samples/qrcode-1`
to `-4`, Apache-2.0, fetched at test time and never committed; expected
texts from each image's `.txt` or `.toml`; files marked `!` are ones
zxing-cpp's own tests expect to fail):

| set | limetools | limetools try_harder | zxing-cpp fast | zxing-cpp default | quirc | qr-scanner | qr-scanner both |
|---|--:|--:|--:|--:|--:|--:|--:|
| qrcode-1 (23) | 96% | 96% | 100% | 100% | 57% | 57% | 57% |
| qrcode-2 (37) | 78% | 78% | 86% | 92% | 46% | 49% | 51% |
| qrcode-3 (52) | 100% | 100% | 100% | 100% | 44% | 92% | 92% |
| qrcode-4 (24) | 71% | 71% | 62% | 62% | 46% | 62% | 62% |
| **all** | **88.2%** | **88.2%** | **89.7%** | **91.2%** | **47.1%** | **69.1%** | **69.9%** |
| wrong results | 0 | 0 | 0 | 0 | 1 | 10 | 10 |
| median time per image | 1.48 ms | 4.45 ms | 0.12 ms | 0.14 ms | 0.76 ms | 2.99 ms | 3.56 ms |

What zxing-cpp reads and this does not (6 images): two QR Model 1 symbols
(`qr-model-1`, `#940`: the 1990s format, not supported here); one under
extreme perspective whose far finders are too squashed to outline
(`30a`); a version 34 symbol on a curved page whose finders disagree with
any single map by a module (`high-res-1`); a tiny symbol whose finders are
4 pixels across (`33`); and a version 1 symbol with no quiet zone and
heavy ink (`#1086`). What this reads and zxing-cpp does not: two of the
wrinkled-paper photos that zxing-cpp's own tests expect to fail. qr-scanner's
10 wrong results are texts decoded in the wrong character set.
quirc's low rate on the synthetic set is mostly its global-ish threshold
on small images with a grey surround, and it has no structured append or
inverted symbols.

## Decode rates: 1D codes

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
| inverted (light on dark) | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% | 100% |
| photo-like (all of the above, milder) | 100% | 100% | 100% | 98% | 100% | 100% | 100% | 100% | 100% |

3,840 images, 3,778 read (98.4%), 5 wrong results reported (all at blur of
half a module or more, where an 8 printed blurred reads as a 2 on every
line). The QR pass runs on these images too (default options read every
format) and reported nothing on any of them.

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

The synthetic set above (3,840 images; every format on, QR included):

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
| inverted (light on dark) | 100% | 100% | 0% | 0% |
| photo-like (all of the above, milder) | 100% | 100% | 18% | 36% |
| **all** | **98.4%** | **98.6%** | **48.1%** | **53.0%** |
| wrong results | 5 | 6 | 28 | 58 |
| median time per image | 2.35 ms | 7.68 ms | 0.40 ms | 0.99 ms |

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

(Measured again for 0.2.0 with the QR pass on: the same rates and no wrong
result, median 1.15 ms an image against 0.94.)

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

1280x720 frames (`examples/speed.rs`: cluttered scenes with one 1D code at
a random angle and distance, no code, four 1D codes, one QR code (versions
1 to 10), or a QR code and a 1D code), mean of 20 frames, best of three
runs each, on a desktop x86_64 with other work running. Times include RGBA
to luma, and every format is on: each frame is read for 1D codes and QR
codes in one call.

| frame | options | native (ms) | WebAssembly in node 26 (ms) | codes read |
|---|---|--:|--:|--:|
| one code | default | 8.7 | 10.2 | 19/20 |
| one code | try_harder | 38.2 | 49.9 | 20/20 |
| no code | default | 9.2 | 12.3 | 0/0 |
| no code | try_harder | 35.8 | 49.2 | 0/0 |
| four codes | default | 11.8 | 14.4 | 80/80 |
| four codes | try_harder | 40.9 | 56.5 | 79/80 |
| one QR code | default | 10.1 | 12.8 | 20/20 |
| one QR code | try_harder | 36.8 | 49.4 | 20/20 |
| QR and 1D code | default | 8.0 | 9.9 | 40/40 |
| QR and 1D code | try_harder | 35.2 | 47.2 | 40/40 |

The target was under 15 ms for a 1280x720 frame with one QR code in
WebAssembly; the default mode takes 13 with every format on. Asking for
fewer formats skips work: QR alone, 6 to 7 ms a frame; the 1D formats
alone, 3.4 ms for one code and 6.4 for four, as in 0.1.0 (the light-on-dark
reading of lines that read nothing costs little). A frame with no code costs about as much as one with a
code because every candidate (shelf edges, text, texture, finder-like
specks) is examined before giving up. zxing-cpp is several times faster
per image natively; qr-scanner, which LimeKit used, takes 3 to 5 ms per
small image for QR alone and reads a third as many of the synthetic set.

## How it writes codes

`src/encode`, written from ISO/IEC 18004 and the 1D standards, sharing the
decoder's tables (`qr::symbol`, the symbologies' patterns).

**QR segmentation.** The text is split into segments by a shortest path
over seven states per character: numeric with 0, 1 or 2 digits into its
group of three, alphanumeric with 0 or 1 characters into its pair, byte,
and Kanji. Every step then costs whole bits (a digit group is 4 + 3 + 3, an
alphanumeric pair 6 + 5, a new segment its mode and count bits), so the
result is the exact minimum, not an estimate: Nayuki's optimal segmenter
(the Java `QrSegmentAdvanced`) counts sixths of a bit and rounds at the
end, libqrencode splits by look-ahead thresholds, qrcode-generator writes
one mode per `addData` call, and ZXing's `MinimalEncoder` is exact too but
searches a graph of every segment start. The search runs per range of
versions with the same count lengths (1-9, 10-26, 27-40), smallest first,
and stops at the first range with a version that holds the data. A unit
test compares it with brute force over every segmentation of 400 short
strings. On mixed content it matters: an order line with a long digit run
and a URL takes version 6 here and version 9 in qrcode-generator and
Nayuki's JavaScript (`bench/encode/bench.mjs`).

Kanji mode needs the host's Shift JIS map (`QrOptions::kanji`; the
browser loader builds one from `TextDecoder("shift_jis")`) and is not used
with an ECI: zxing-cpp decodes Kanji segments in the ECI's character set,
this crate's decoder (and the standard) as Shift JIS, so readers disagree.

**Codewords and matrix.** Reed-Solomon check codewords from a generator
kept as logarithms; the matrix built once with each module's kind in its
byte (bit 0 dark, bits 1-3 the kind); each of the eight masks applied to a
copy and scored by the standard's penalties (runs of five or more, 2x2
blocks, 1:1:3:1:1 patterns with four light modules' worth beside them,
outside the symbol counting as light, and the dark share), scoring stopped
as soon as a mask passes the best so far; or the mask the caller fixed.
Options: a version range (equal ends fix the version), a fixed mask,
raising the level while the version holds the data, ECI, binary input,
and explicit segments (FNC1 first and second position, structured
append).

**1D.** EAN-13, EAN-8, UPC-A and UPC-E with check digits computed (or a
given one checked), UPC-E also from the UPC-A it compresses; Code 128 by a
shortest path over (position, code set) where each step is a character in
the current set, two digits in set C, a shift between A and B, or a latch,
so the symbol has the fewest characters (checked against brute force),
with FNC4 for ISO-8859-1 and GS1-128 (FNC1 first, GS as the separator);
Code 39 with the modulo-43 check character and Full ASCII; ITF with the GS1
check digit (ITF-14); Codabar with any start and stop letters. Widths come
out in modules (wide elements at the chosen ratio, 2 to 3), with the
indices of the bars drawn long (guard bars) and the quiet zones each
standard asks for.

**Checked.** `tests/encode.rs` draws every version at every level, every
mask, binary data, mixed modes with Kanji and ECI, and every 1D format to
pixels and reads them back with this crate's decoder; `bench/encode.py`
reads the 680 symbols of `examples/encode_set.rs` (all 40 versions at all
four levels twice, masks fixed and chosen, Kanji and ECI mixes; 40 random
symbols of each 1D format with every option, 80 of Code 128) with
zxing-cpp 3.2.2: all 680 read back as the text they were written from.

**Speed and size** (`bench/encode/bench.mjs`, node 26; the time to make
the module matrix, median of five rounds of at least 200 ms each):

| input | version | ours, µs | qrcode-generator 2.0.4, µs | Nayuki 1.8.0, µs |
|---|---|--:|--:|--:|
| URL, M | 3 | 52 | 730 | 381 |
| Wi-Fi, Q | 5 | 105 | 1,121 | 609 |
| vCard, M | 10 | 301 | 2,905 | 1,553 |
| order line with digits, M | 6 (theirs 9) | 132 | 2,334 | 1,251 |
| 1 KB text, L | 22 | 1,027 | 10,742 | 5,069 |
| 2,900 bytes, L | 40 | 3,126 | 33,060 | 14,728 |
| 7,000 digits, L | 40 | 2,748 | 32,289 | 14,542 |
| 1,250 bytes, H | 40 | 3,057 | 29,099 | 14,604 |

| download | bytes | gzip -9 | brotli |
|---|--:|--:|--:|
| barcode-encode-qr.wasm + barcode-encode.js (minified) | 28,529 | 13,912 | 12,144 |
| qr-code-styling 1.9.2 (what LimeKit loaded; bundles qrcode-generator) | 48,174 | 14,121 | 12,361 |
| qrcode-generator 2.0.4 (minified) | 20,887 | 7,593 | 6,650 |
| Nayuki 1.8.0 (minified) | 11,504 | 4,048 | 3,618 |

So: 5 to 18 times faster than both, smaller versions on mixed content,
and smaller than the library LimeKit replaces with it, but larger than a
bare JavaScript QR encoder. Of the module's 24.7 KB about 5 KB is Rust's
panic formatting, bounds-check failure paths and allocator (the same in
every module built on stable Rust), and the bit writer is kept out of line
(inlined, it was 4 KB more). The 1D encoder is its own build,
`barcode-encode-1d.wasm` (20.0 KB, 9.1 KB gzipped), so a QR page does not
fetch it.

## Limits (0.3.0)

- No Micro QR, rMQR, QR Model 1, Data Matrix, Aztec or PDF417; no
  EAN-2/EAN-5 add-ons, Code 93 or GS1 DataBar. Code 39 Full ASCII and
  check characters are not applied (the raw text is returned).
- Structured append is reported per symbol (`QrInfo::sequence`); joining
  the parts is left to the caller.
- QR text in character sets other than UTF-8 and ISO-8859-1 (Shift JIS,
  ECI-named sets) is returned as bytes with the set's label; `text` holds
  them as ISO-8859-1 until a host decodes them (`barcode.js` does).
- ITF needs at least 6 digits and two agreeing scan lines.
- Blur past about 0.6 module of standard deviation reads poorly in every
  format; codes on strongly curved surfaces read poorly in 1D, and in QR
  below version 7 (no alignment patterns to follow the curve).
- The encoder writes no Micro QR, rMQR, Data Matrix or PDF417, no EAN-2/5
  add-ons, and does not split long data into structured-append symbols
  itself (it writes the header for a part it is given). Kanji mode needs a
  Shift JIS map from the host.

## Testing

```
cargo test -p limetools-barcode                    # unit, synthetic round trips, fixtures
cargo run --release -p limetools-barcode --features testkit --example rates     # the 1D table
cargo run --release -p limetools-barcode --features testkit --example qr_rates  # the QR table
cargo run --release -p limetools-barcode --features testkit --example speed     # the speed table
cargo run --release -p limetools-barcode --features testkit --example fixtures  # rewrite tests/fixtures
cargo run --release -p limetools-barcode --features testkit --example qr_debug -- FILE.pgm  # the QR detector's view
cargo run --release -p limetools-barcode --example encode_set -- bench/out/encode && python bench/encode.py  # the encoder against zxing-cpp
(cd bench/encode && npm install) && node bench/encode/bench.mjs  # the QR encoder against qrcode-generator and Nayuki
```

The `testkit` feature (never in the shipped module) holds the scene
renderer, a test encoder for every 1D format (kept apart from
`barcode::encode` so the two check each other) and, for QR, a thin wrapper
over `barcode::encode::qr`. The encoders share the decoder's symbol
tables, so on their own they could not catch a wrong table entry;
`bench/compare.py` decodes its images with zxing-cpp too, which is the
independent check: zxing-cpp read 310 of the 320 clean images, at least
34 of 40 of every format. The QR encoder is checked the same way (zxing-cpp
reads every clean synthetic QR image, all versions and levels), and the
other way round: LimeKit's tests read symbols from qrcode-generator, an
independent encoder, through the built module. `tests/qr.rs` covers every
version and level, the modes, damage to the correction limit, mirrored and
inverted symbols, two symbols in one image, and hostile input (noise,
symbols cut by the edge, random grids, which must never panic or read).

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

For the encoder:

- **ISO/IEC 18004** (QR), **ISO/IEC 15420, 15417, 16388, 16390** and AIM's
  Codabar specification for the symbols, their tables and the mask
  penalty rules.
- **Nayuki's QR Code generator** (MIT): the run-history way of scoring
  finder-like patterns with the area outside the symbol as light, and its
  optimal segmentation as the thing to beat (here exact in whole bits).
- **ZXing** (Apache-2.0): its QR `Encoder` and `MinimalEncoder`, and its
  1D writers (`Code128Writer`'s set choice, the Code 39 Full ASCII table).
- **qrcode-generator** (Kazuhiko Arase, MIT): what LimeKit used through
  qr-code-styling, and the speed and size baseline.
- **libqrencode** (Kentaro Fukuchi, LGPL-2.1): its look-ahead segment
  splitting, which the exact search replaces.

For QR codes:

- **ISO/IEC 18004** for the symbol: its tables (error correction blocks,
  alignment positions, the BCH codes of format and version information,
  masks, modes) are facts of the symbology, written out here.
- **ZXing / zxing-cpp** (Apache-2.0): finder patterns found by
  1:1:3:1:1 runs checked across, the hybrid binarizer's block thresholds,
  format information decoded as the nearest valid code, mirrored symbols
  read transposed; zxing-cpp's sampling of large symbols piece by piece
  and its finder outlines.
- **quirc** (ISC): measuring each finder's outline rather than its centre,
  and counting the timing patterns for the symbol's size.
- **BoofCV** (Apache-2.0): finder patterns as quadrilaterals and a
  homography fitted to every known point of the symbol.
- **ZBar** (LGPL-2.1, its QR decoder by Timothy Terriberry): Reed-Solomon
  decoding with erasures.
- **jsQR** (Apache-2.0) and **qr-scanner** (MIT): trying both polarities;
  qr-scanner is what LimeKit used before this.

What it does differently: both polarities in one row scan; finder tests on
like-edge distances; the corner finder chosen by its own sides; the size
read from version information or timing patterns before any sampling; a
cheap timing test that turns away false triples before the costly steps;
every known point in one fit plus locally weighted fits that follow a
curved page; a per-symbol threshold with a confidence per module; and
erasure decoding from those confidences.

What this decoder does differently from those: it locates first and reads
along each code's own angle (any rotation at no extra cost, where ZXing
tries a few fixed rotations); it thresholds per edge between local
envelopes rather than per image; it corrects print gain from the guard
bars and classifies bars and spaces apart; it refuses EAN symbols with two
doubtful digits; and it reads a line a second time with a stricter
threshold when the first reading finds nothing.
