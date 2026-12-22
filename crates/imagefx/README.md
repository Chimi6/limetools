# imagefx

Colour quantisation, dithering, animated GIF and APNG writing and reading,
and lossless PNG, written from scratch in Rust for LimeKit's GIF tools
(Video to GIF, GIF Maker) and Pixel Studio's animation import and export.
`no_std` (with `alloc`); its one dependency is the workspace's own `hash`
crate (CRC-32 for PNG chunks). The WebAssembly module and its loader are
in `wasm/imagefx`.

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
- **PNG and APNG** (`PngEncoder`): lossless, every pixel decodes to the
  exact RGBA given; palette (1 to 8 bits, `tRNS`), grey, RGB (with a
  `tRNS` key) or RGBA, whichever holds the picture; a caller's palette
  order, or an exact palette; per-frame delays, the APNG disposal and
  blend operations chosen per frame, still frames merged; effort 0 to 9.
- **Read GIF, PNG and APNG** (`Decoder`) as browsers show them, frame by
  frame, robust to broken files; GIF frames also raw (indices, palette,
  rectangle), for editors that keep the file's palette.

### Who owns what: Sublime and imagefx

File formats belong to **Sublime**, the owner's converter
(github.com/Chimi6/Sublime), as PDF does for the pdf module: Sublime
converts still images (it writes PNG today) and will own animated GIF and
APNG decoding and encoding (frames, timing, disposal, palettes) behind its
`images` feature ("GIF comes back as animation" is on its list). imagefx
keeps the editor side: quantising, dithering, palette-exact frames for
Pixel Studio, frame tools. Until Sublime ships those codecs, imagefx has
its own, written for 0.2.0, and they are **TEMPORARY(sublime)**: `gif`,
`lzw`, `gifdec`, `png`, `pngdec`, `deflate`, `inflate` and `decode` are
reached only through `codec`, the seam where Sublime's codecs will plug
in. The WebAssembly exports and `imagefx.js` (`createIndexedGif`,
`createApng`, `encodePng`, `decode` with raw frames) stay the same when
they do.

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

**Lossy LZW** (`lossy`, 0 to 200; the idea is gifsicle's `--lossy`). A
string in the table need not match the pixels exactly: the coder searches
the trie depth first for the longest string whose every pixel is within
`0.3 * lossy` levels (weighted for the eye) of the colour wanted, the
cheapest of equals. Unchanged pixels may be the transparent index or any
colour near them, and a changed pixel near enough to what is on screen may
stay. The picture kept for the next frame is what was actually written, so
errors never add up from frame to frame. Each frame is also coded exactly,
and that is kept when it is no larger.

**Size.** The crate sorts with one radix sort of its own: each use of the
standard library's generic sorts added 5 to 10 KB of WebAssembly. Built
with `opt-level = "s"`: 3 and `+simd128` were measured and gave nothing
(the hot loops are table reads and the serial error diffusion; 575 to 610
ms either way for the smoke test's 75 frames) for 2 to 4 KB more.

**DEFLATE** (`deflate`, `inflate`; TEMPORARY(sublime)). The PNG writer
needs a compressor that does well on filtered pixel art (long runs,
repeats a row or a frame apart, few byte values). limetools had none of its
own (the pdf module borrows Sublime's, which is `std`-only and has one
level), so this one is written for that data, with effort levels: stored
(0); greedy hash-chain matching (1 to 3); lazy matching (4 to 6, the
default 6); and optimal parsing (7 to 9), Zopfli's method re-derived: every
match length at every position found once, a shortest path through the
bytes priced by the block's Huffman statistics, re-estimated and searched
again (4, 4 or 8 passes). Huffman code lengths are limited to 15 bits by
package-merge, which is optimal. Blocks are chosen by cost: symbols are cut
into pieces of 2048 and a piece joins the block before it when one block
of both is cheaper than two, each block written stored, fixed or dynamic,
whichever is smallest. The inflater checks every code table, length and
distance, never writes past the caller's limit, and refills its bit
buffer eight bytes at a time.

**PNG writer** (`png`). The form is the smallest that holds the picture
exactly (see "What it does"). Translucent palette entries go first so
`tRNS` stops early; a preferred palette order (Pixel Studio passes its
own) keeps the file's palette in the artist's order. Indexed and sub-byte
rows are not filtered (libpng's advice, confirmed on sprites); other rows
get the best of a per-row minimum-sum-of-absolute-values choice and the
five fixed filters, measured by compressing. Same RGBA in, same bytes
out.

**APNG.** The writer keeps what the viewer sees and, for every frame,
tries the previous frame's three disposals (leave, clear, restore) with
this frame's two blends (replace, or draw over with unchanged pixels
transparent, when every changed pixel is opaque), each giving the
rectangle of pixels that differ; it writes the smallest (by compressed
size at effort 7 and up, by area below). A frame that changes nothing
lengthens the previous frame. An opaque animation with more than 256
colours gets an unused colour as its `tRNS` key so frames can still be
drawn over. UPNG.js tries two of these (leave or clear, then blend if it
looks safe) and decides by area.

**Readers** (`gifdec`, `pngdec`, `decode`). The file is walked once to
find frames (nothing decompressed), then frames are decoded one at a time
onto a canvas, as browsers composite them: GIF disposal 2 clears to
transparent (not the background colour), 3 restores; APNG "over" is
non-premultiplied source-over; an APNG default image without its own
`fcTL` is not a frame; an APNG that breaks the rules (frames outside the
image, sequence numbers out of order) shows its default image, as browsers
do. Truncated files keep the frames and rows they have; a damaged critical
chunk ends the file; sizes are checked against a pixel limit before
anything is allocated; the GIF LZW decoder stops at the first impossible
code instead of guessing. Every PNG colour type and depth, Adam7, 16-bit
samples (rounded to 8).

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

### PNG, APNG and GIF for pixel art (0.2.0)

Pixel Studio-like sprites (`bench/anim/compare.mjs`): five animations from
a 16x16 icon to a 128x96 scene with 24 frames, 4 to 32 colours,
transparent backgrounds, colour cycling, a translucent shadow, at 1x and
4x; sprite sheets of all their frames. The libraries are what Pixel Studio
used before (UPNG.js 2.1 with pako 1.0, gifenc 1.0.3, gifuct-js 2.1.2), as
it called them. imagefx as WebAssembly, everything under node 26 on one
desktop core; median times of many runs. Every output is decoded back and
compared pixel for pixel before it counts.

| task | imagefx | against | bytes, all sprites | time, all sprites |
|---|---|---|--:|--:|
| APNG encode | effort 6 | UPNG.js | 45,832 vs 48,006 (-4.5%) | 65 vs 159 ms (2.5x faster) |
| APNG encode | effort 9 | UPNG.js | 41,430 vs 48,006 (-13.7%) | 1,814 vs 159 ms |
| sheet PNG encode | effort 6 | UPNG.js | 49,424 vs 57,328 (-13.8%) | 52 vs 165 ms (3.2x faster) |
| sheet PNG encode | effort 9 | UPNG.js | 39,778 vs 57,328 (-30.6%) | 2,098 vs 165 ms |
| GIF encode (indexed) | | gifenc | 58,838 vs 65,757 (-10.5%) | 2.5 vs 2.6 ms (1.1x) |
| APNG decode | | UPNG.js | | 31 vs 47 ms (1.5x faster) |
| GIF decode | | gifuct-js | | 1.7 vs 4.8 ms (2.9x faster) |

Effort 6 is both smaller and faster than UPNG.js on every sprite; effort 9
buys another 10 to 25% for ten times the time, which on a real sprite is
milliseconds (a 32x32, 8-frame walk: 1.9 ms). GIF encoding is faster on
the larger sprites and a few microseconds slower on the tiniest (16x16,
the fixed cost of a call into the module); its files are 10 to 35%
smaller (only changed rectangles, transparent runs). The GIF writer was
sped up for 0.2.0 by a row-wise diff pass, a reused frame buffer and an
LZW table sized to the alphabet (it was 2 MB for every GIF; 32 KB for
4-bit pixel art).

Agreement with other decoders: `bench/anim/oracle.mjs` writes 18 PNGs,
APNGs and GIFs (sprites, a translucent shadow, a photo, a translucent
picture, efforts 1, 6, 9) and `bench/anim/oracle.py` decodes them with
Pillow: all 18 agree pixel for pixel. The other way, `foreign.py` writes 23
files with Pillow and ImageMagick (APNG disposal and blend combinations,
a hidden default image, GIF disposal 1 to 3, interlaced GIF and PNG,
1-bit to 16-bit, grey, palette) and `foreign.mjs` decodes them with
imagefx: all 23 agree with Pillow (three Pillow departures from the
specifications are avoided there and noted in the script).

## Limits

- One-bit transparency (alpha below 128 is transparent), as GIF has. An
  RGBA (PNG-8 with alpha) quantiser is for a later version.
- No resampling yet: frames come in at the size wanted (the browser's
  canvas scales them in LimeKit).
- The global palette is built from the frames passed to `observe`, or from
  the first frame if none were: a clip whose colours change completely
  wants every frame observed (or per-frame palettes).
- Lossy compression does not diffuse the error it makes, so a strong
  setting shows streaks in gradients, as every lossy GIF coder's does.
- PNG: 16-bit samples are read rounded to 8 bits and never written; no
  colour management (`gAMA`, `iCCP` are ignored, as in most browsers'
  defaults for untagged sprites); no Adam7 output.
- The APNG writer holds every frame until `finish` (the frame count and
  colour type come first in the file).

## Testing

```
cargo test -p limetools-imagefx            # unit tests and tests/gif.rs
cargo run --release -p limetools-imagefx --features testkit --example gifbench -- synth clip.rgba 480 270 75
cargo run --release -p limetools-imagefx --features testkit --example gifbench -- encode clip.rgba 480 270 out.gif
cargo run --release -p limetools-imagefx --features testkit --example gifbench -- metrics clip.rgba 480 270 15 out.gif
cargo run --release -p limetools-imagefx --features testkit --example gifdecode -- out.gif
node bench/gif/compare.mjs --video name=clip.mp4 --gifenc path/to/gifenc.esm.js
```

`tests/anim.rs`: PNG round trips in every form and effort, palette order
(preferred and exact), APNG round trips by timeline (translucent pixels,
every effort, optimised or not, true colour), still frames merging, the
APNG specification's disposal and blend behaviours on hand-made files
(including "previous" on the first frame and the hidden default image),
invalid animations falling back to the default image, every PNG colour
type, bit depth and interlacing against an independent expectation, GIF
features (interlacing, local palettes, disposal 3, transparency, loop
count, comments, raw frames), agreement with the test kit's GIF decoder,
and hostile input: every truncation, thousands of random byte changes,
random bytes behind real signatures, absurd sizes; nothing may panic.

```
node bench/anim/compare.mjs --node-modules path/to/node_modules   # upng-js, pako, gifenc, gifuct-js
node bench/anim/oracle.mjs out && python3 -I bench/anim/oracle.py out
python3 -I bench/anim/foreign.py out2 && node bench/anim/foreign.mjs out2
node bench/anim/efforts.mjs                                         # every PNG effort on one sheet
cargo run --release -p limetools-imagefx --example deflatetune -- sheet.rgba 2560 1920
cargo run --release -p limetools-imagefx --example gifspeed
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
  improve on. **giflib** and **gifuct-js** (Matt Way; MIT): GIF decoding,
  and how decoders treat broken files.
- **UPNG.js** (Photopea; MIT) and **apngasm** (Max Stepin; zlib): APNG
  frame-difference choices (UPNG's leave-or-clear and blend test is what
  the six-way choice here extends). The **APNG specification** (Mozilla)
  and **libpng's APNG patch**: compositing, the default image, sequence
  rules. The **PNG specification** (W3C, third edition), **PngSuite**
  (Willem van Schaik) for the cases.
- **zlib** (Gailly and Adler), **Zopfli** (Alakuijala and Vandevenne,
  Google; Apache-2.0) and **pako**: DEFLATE; lazy matching from zlib,
  the iterated shortest-path parse from Zopfli. L. Larmore and D.
  Hirschberg, "A fast algorithm for optimal length-limited Huffman codes"
  (1990), for package-merge.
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
  extension, for the format; RFC 1950 and 1951 for zlib and DEFLATE.
