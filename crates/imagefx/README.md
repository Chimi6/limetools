# imagefx

Colour quantisation, dithering and a streaming animated-GIF encoder,
written from scratch in Rust for LimeKit's GIF tools (Video to GIF, GIF
Maker), with Pixel Studio's palette-exact GIF export in mind. `no_std`
(with `alloc`), no dependencies. The WebAssembly module and its loader
are in `wasm/imagefx`.

```rust
use imagefx::{AnimEncoder, AnimOptions, Dither};
let (w, h) = (480u16, 270u16);
let frames: Vec<Vec<u8>> = vec![vec![128; 480 * 270 * 4]; 3]; // RGBA
let mut gif = AnimEncoder::new(AnimOptions { width: w, height: h, dither: Dither::FloydSteinberg, ..Default::default() });
for f in &frames { gif.observe(f); }            // one palette from every frame
let mut bytes = Vec::new();
for f in &frames { gif.push(f, 67); bytes.extend(gif.take()); } // streams
bytes.extend(gif.finish());
```

## What it does

- **Quantise** up to 256 colours from one image or many frames: a global
  palette for an animation (no flicker), or one per frame.
- **Remap** pixels to a palette with Floyd–Steinberg, Atkinson, Bayer 8x8,
  blue-noise or no dithering, at any strength. Exact when the palette holds
  every colour (pixel art stays pixel-perfect).
- **Encode** an animated GIF frame by frame: per-frame delays (in ms,
  rounded to centiseconds without drift), loop count, transparency, the
  disposal methods, and only the rectangle that changed per frame.
- From already-indexed frames too (`GifEncoder`): nothing quantised,
  nothing dithered, the palette written as given.

## How

**Histogram.** Every opaque colour of every frame, counted at full 24-bit
precision until there are more than 64 K to 256 K distinct ones (by
speed); then one bit per channel is dropped at a time, the entries merged.
Each entry keeps the exact sum of its colours, so its mean is exact at any
precision. Runs of one colour skip the hash lookup.

**Palette, in Oklab.** Colours are compared in Oklab (Ottosson 2020), where
distance follows what the eye sees far better than RGB; the conversion is
a matrix, a cube root and a matrix, done per histogram entry and per cache
cell, never per pixel. The palette is chosen in two steps:

1. *Variance splitting.* One box holds every colour. The box with the most
   squared error is split at the cut that leaves the least total error in
   the two halves, found exactly from prefix sums over its colours sorted
   along an axis (all three axes tried at speeds 1 to 4, the widest one
   above). That is Wu's criterion (1991) on the actual colours instead of a
   33-level grid, and what median cut (Heckbert 1982; pngquant, FFmpeg's
   `palettegen`) becomes when the cut minimises error instead of halving
   the population.
2. *k-means.* Lloyd iterations (libimagequant's "Voronoi iterations"):
   each colour joins its nearest entry, each entry moves to its colours'
   mean, while the error falls by more than 0.01%. An entry left empty
   moves to the worst-served colour. Nearest-entry search is Orchard's
   (1991): every entry keeps the others sorted by distance, and a search
   from a good guess (the colour's previous entry) stops at the first
   entry farther than twice the guess's distance: exact, a handful of
   tests instead of 256.

With no more distinct colours than wanted, the palette is exactly those
colours (lossless).

**Remapping.** Nearest colours come through a cache of 64³ sRGB cells (128³
at speeds 1 and 2): the first pixel in a cell runs the Orchard search from
the previous answer, every other pixel is one table read. A cell spans two
levels either way of its centre; gifenc's cache is 5-6-5 bits. Error
diffusion works on sRGB values, serpentine, with two guards against the
"speckle" a sparse palette causes (a pixel of far-off colour when error has
piled up): the error a pixel passes on is capped at 64 a channel, and cut
to three quarters when it exceeds half the palette's typical spacing. On
the photographic clips below that guard alone is worth 1.2 to 2.8 dB of
PSNR over textbook Floyd–Steinberg with the same palette. Ordered dithers
offset every channel by the threshold times the palette's median
neighbour spacing; the blue-noise map is made at first use by Ulichney's
void-and-cluster method (64x64, Gaussian sigma 1.5).

**Temporal stability.** Error diffusion in an animation makes still areas
shimmer: a small change upstream reroutes the error and flips the dither
pattern downstream, which looks like crawling noise and defeats
frame-difference compression. Here a pixel keeps the colour already on
screen whenever that colour is within a tolerance of the best new choice
(`quality` 100: only if it is no worse; 90: 3 sRGB units), and the error is
diffused from the colour actually kept, so the dither stays correct around
it. Kept pixels become "leave what is there". gifski and FFmpeg's
`diff_mode=rectangle` attack the same problem with denoising or by
dithering only the changed rectangle; this keeps the dither everywhere and
the file small.

**Encoding.** The encoder holds the picture the viewer sees and, per frame:
drops every pixel whose colour does not change (whatever the remapper
chose); writes the bounding rectangle of the rest; inside it, encodes the
unchanged pixels both as the transparent index and as their own colour and
keeps the smaller (transparent runs usually win; a frame where nearly
everything changed is often smaller without); merges a frame that changes
nothing into the previous delay; and makes pixels turn transparent by
giving the previous frame "restore to background", its rectangle widened
to cover them (so one frame is held back until the next arrives). The LZW
code size is the smallest the frame's indices allow. Delays are rounded so
they add up (15 fps: 7, 7, 6 centiseconds) and never go below 2 (browsers
play 0 and 1 as 10).

**LZW.** The string table is a trie in a flat array, `child[code * 2^n +
symbol]`: extending the current string is one read, no hashing (gifenc and
`compress` hash into 5003 slots). A reset clears only the entries that were
set. A full table is kept while its codes stay as short as before it
filled ("deferred clear", allowed by the GIF specification and read by
every decoder) and cleared when they grow by 6%.

**Size.** The crate sorts with one radix sort of its own: each use of the
standard library's generic sorts added 5 to 10 KB of WebAssembly. Built
with `opt-level = "s"`: 3 and `+simd128` were measured and gave nothing
(the hot loops are table reads and the serial error diffusion; 575 to 610
ms either way for the smoke test's 75 frames) for 2 to 4 KB more.

## Results

480x270, 75 frames at 15 fps (a 5-second clip), the same RGBA frames given
to every encoder; quality is what a viewer sees (every GIF decoded and
composited, frames compared by index, or by their delays where an encoder
merged frames). Sizes in KB, times in ms on one desktop core (imagefx as
WebAssembly under node 26; FFmpeg 7 and ImageMagick 7 native, FFmpeg
threaded). PSNR in dB over RGB; ΔE is mean CIEDE2000, per pixel, and after
a 3x3 blur of both images (what the eye sees at a normal distance, where
dither averages out). `node bench/gif/compare.mjs` reproduces it.

| clip | encoder | size KB | time ms | PSNR dB | ΔE2000 pixel | ΔE2000 blurred | frames | plays ms |
|---|---|--:|--:|--:|--:|--:|--:|--:|
| mandelbrot | imagefx | 4601 | 627 | 35.86 | 0.804 | 0.251 | 75 | 5000 |
| mandelbrot | imagefx q100 | 4650 | 620 | 35.87 | 0.802 | 0.251 | 75 | 5000 |
| mandelbrot | imagefx blue noise | 4554 | 593 | 35.18 | 0.923 | 0.407 | 75 | 5000 |
| mandelbrot | imagefx per-frame palettes | 5163 | 1473 | 36.37 | 0.722 | 0.229 | 75 | 5000 |
| mandelbrot | imagefx no dither | 4049 | 480 | 36.58 | 0.723 | 0.396 | 75 | 5000 |
| mandelbrot | ffmpeg (LimeKit's old command) | 5000 | 447 | 33.17 | 0.949 | 0.344 | 75 | 5000 |
| mandelbrot | ffmpeg tuned | 5083 | 440 | 33.38 | 0.917 | 0.324 | 75 | 5000 |
| mandelbrot | ImageMagick | 4702 | 1786 | 37.33 | 0.846 | 0.443 | 75 | 5250 |
| mandelbrot | gifenc | 3230 | 405 | 35.90 | 1.269 | 0.806 | 75 | 5250 |
| testsrc2 | imagefx | 781 | 428 | 41.27 | 0.124 | 0.040 | 75 | 5000 |
| testsrc2 | imagefx q100 | 782 | 427 | 41.28 | 0.124 | 0.040 | 75 | 5000 |
| testsrc2 | imagefx blue noise | 748 | 408 | 41.07 | 0.195 | 0.149 | 75 | 5000 |
| testsrc2 | imagefx per-frame palettes | 843 | 869 | 42.72 | 0.104 | 0.034 | 75 | 5000 |
| testsrc2 | imagefx no dither | 690 | 364 | 42.05 | 0.109 | 0.066 | 75 | 5000 |
| testsrc2 | ffmpeg (LimeKit's old command) | 778 | 327 | 39.48 | 0.145 | 0.046 | 75 | 5000 |
| testsrc2 | ffmpeg tuned | 785 | 286 | 38.90 | 0.202 | 0.089 | 75 | 5000 |
| testsrc2 | ImageMagick | 650 | 1352 | 42.80 | 0.179 | 0.098 | 75 | 5250 |
| testsrc2 | gifenc | 807 | 864 | 42.74 | 0.242 | 0.169 | 75 | 5250 |
| forest | imagefx | 8128 | 666 | 40.61 | 1.374 | 0.587 | 75 | 5000 |
| forest | imagefx q100 | 8436 | 547 | 40.73 | 1.353 | 0.579 | 75 | 5000 |
| forest | imagefx blue noise | 7834 | 507 | 40.83 | 1.299 | 0.777 | 75 | 5000 |
| forest | imagefx per-frame palettes | 8413 | 2633 | 40.26 | 1.440 | 0.631 | 75 | 5000 |
| forest | imagefx no dither | 7830 | 480 | 41.67 | 1.250 | 0.748 | 75 | 5000 |
| forest | ffmpeg (LimeKit's old command) | 9329 | 783 | 40.12 | 1.266 | 0.654 | 75 | 5000 |
| forest | ffmpeg tuned | 9300 | 791 | 40.19 | 1.265 | 0.659 | 75 | 5000 |
| forest | ImageMagick | 7523 | 1877 | 40.62 | 1.721 | 0.829 | 75 | 5250 |
| forest | gifenc | 6209 | 432 | 38.32 | 2.193 | 1.274 | 75 | 5250 |
| cups | imagefx | 1664 | 494 | 38.56 | 1.170 | 0.587 | 75 | 5000 |
| cups | imagefx q100 | 1796 | 528 | 38.60 | 1.162 | 0.580 | 75 | 5000 |
| cups | imagefx blue noise | 1525 | 539 | 38.53 | 1.181 | 0.705 | 69 | 5000 |
| cups | imagefx per-frame palettes | 1822 | 3822 | 39.18 | 1.118 | 0.546 | 75 | 5000 |
| cups | imagefx no dither | 1439 | 734 | 39.37 | 1.091 | 0.702 | 68 | 5000 |
| cups | ffmpeg (LimeKit's old command) | 2253 | 1029 | 36.22 | 1.316 | 0.631 | 75 | 5000 |
| cups | ffmpeg tuned | 2377 | 771 | 36.46 | 1.315 | 0.632 | 75 | 5000 |
| cups | ImageMagick | 1760 | 1565 | 38.35 | 1.278 | 0.759 | 75 | 5250 |
| cups | gifenc | 3241 | 631 | 36.99 | 1.582 | 1.090 | 75 | 5250 |

In short, against FFmpeg as LimeKit called it: smaller files on three
clips (8, 13 and 26%) and the same size on `testsrc2`, with 0.5 to 2.7 dB
more PSNR and a lower blurred CIEDE2000 on all four; per-pixel CIEDE2000 is
lower on three (FFmpeg's sierra dither is a little finer on `forest`).
ImageMagick writes slightly smaller files on `forest` and `testsrc2` and a
higher PSNR on the two synthetic clips (it gives every frame its own
palette), with a worse CIEDE2000 on all four, at three times the time,
and it cannot write 15 fps (every delay becomes 7 cs: 5.25 s instead of
5). gifenc has no dithering: against "imagefx no dither" it is smaller on
`mandelbrot` and `forest` and far worse on CIEDE2000 everywhere (its
5-6-5 colour cache). Per-frame palettes pay off on clips whose colours
keep changing (`mandelbrot`, `cups`) at two to seven times the time.

Clips: `forest` and `cups` are slow pans over two photographs (KDE's "Path"
and "ColorfulCups" wallpapers), `mandelbrot` and `testsrc2` are FFmpeg's
test sources (a zoom where every pixel changes every frame, and synthetic
graphics). gifski and gifsicle were not installed on the measuring
machine; the script runs them when they are.

## Limits (0.1.0)

- One-bit transparency (alpha below 128 is transparent), as GIF has. An
  RGBA (PNG-8 with alpha) quantiser is for a later version.
- No resampling yet: frames come in at the size wanted (the browser's
  canvas scales them in LimeKit).
- The global palette is built from the frames passed to `observe`, or from
  the first frame if none were: a clip whose colours change completely
  wants every frame observed (or per-frame palettes).
- No lossy LZW (gifsicle's `--lossy`) yet.

## Testing

```
cargo test -p limetools-imagefx            # unit tests and tests/gif.rs
cargo run --release -p limetools-imagefx --features testkit --example gifbench -- synth clip.rgba 480 270 75
cargo run --release -p limetools-imagefx --features testkit --example gifbench -- encode clip.rgba 480 270 out.gif
cargo run --release -p limetools-imagefx --features testkit --example gifbench -- metrics clip.rgba 480 270 15 out.gif
cargo run --release -p limetools-imagefx --features testkit --example gifdecode -- out.gif
node bench/gif/compare.mjs --video name=clip.mp4 --gifenc path/to/gifenc.esm.js
```

`tests/gif.rs` encodes, decodes with the test kit's decoder (which
composites frames as browsers do) and checks pixels exactly for palettes
that fit, disposal and transparency, delays without drift, PSNR and
CIEDE2000 floors for every dither in both palette modes, that the
frame-difference optimisation shrinks a mostly still clip by more than
10%, and hostile sizes (1x1, 1x300, no frames, all transparent).

## Credits

Written from scratch; these were studied for their approaches, and none of
their code is used:

- **libimagequant / pngquant** (Kornel Lesiński; GPL-3.0 or commercial):
  median cut refined by Voronoi (k-means) iterations, a perceptual colour
  space, limiting dither error where it would leave speckles. **gifski**
  (AGPL-3.0): temporal stability as a first-class goal for GIF from video.
- **gifsicle** (Eddie Kohler; GPL-2.0): frame-difference optimisation,
  transparency for unchanged pixels, choosing between encodings by size.
- **FFmpeg** `palettegen` / `paletteuse` (LGPL-2.1): the per-clip palette
  and the `diff_mode=rectangle` idea; the comparison baseline (it was
  LimeKit's Video to GIF engine).
- **gifenc** (Matt DesLauriers; MIT): a small, fast JavaScript encoder; its
  RGB565 colour cache and hashed LZW are what the cache and trie here
  improve on.
- **NeuQuant** (Anthony Dekker, 1994) and octree quantisation (Gervautz and
  Purgathofer, 1988): studied, not used; k-means after a variance split
  measured better here.
- Papers: X. Wu, "Efficient Statistical Computations for Optimal Color
  Quantization" (Graphics Gems II, 1991); P. Heckbert, "Color Image
  Quantization for Frame Buffer Display" (1982); M. T. Orchard and C. A.
  Bouman, "Color Quantization of Images" (1991); R. Floyd and L. Steinberg
  (1976); B. Bayer (1973); R. Ulichney, "The void-and-cluster method for
  dither array generation" (1993); B. Ottosson, "A perceptual color space
  for image processing" (Oklab, 2020); Bill Atkinson's dither (Apple,
  1984).
- The GIF89a specification (CompuServe, 1990) and the NETSCAPE2.0 looping
  extension, for the format.
