# Changelog

All notable changes to limetools, by module. Newest first. Follows the Keep
a Changelog layout, with one heading per module release
(`## [<module> <version>] - <date>`), which is what the release notes are
cut from. Every change a user can see adds a line under Unreleased.

## [Unreleased]

## [hash 0.1.0] - 2026-12-10

The third module: MD5, SHA-1, SHA-224, SHA-256, SHA-384, SHA-512 and
CRC-32 written from scratch in Rust, as a 25 KB WebAssembly module (9.4 KB
brotli) with a dependency-free JavaScript loader. Made for checking a
download against its published checksum in the browser.

### Added

- Streaming hashers for all seven algorithms, and one hasher running any
  set of them over a single pass of the data; one-shot `digest` and
  `digestAll`.
- `hash.js`: `load`, `create(name | names)` with `update`, `digest`,
  `free`, and the zero-copy `input(n)`/`commit(k)` that writes straight
  into the module's buffer; strings hashed as UTF-8; `hex`.
- Speed (64 MB in 1 MiB updates, Firefox 162): MD5 842, SHA-1 727, SHA-256
  358, SHA-512 516, CRC-32 2560 MB/s, five to nine times LimeKit's former
  TypeScript hashers; all five SHA/MD5 digests in one pass at 106 MB/s.
- Tested against RFC 1321 and the FIPS 180 examples, one million `a`s,
  every length across the block boundaries in any chunking, length fields
  past 2^32 and 2^61 bytes, and node:crypto over random data and Monte
  Carlo chains (`wasm/hash/smoke.mjs`, in CI).
- Release zip with `hash.wasm`, `hash.js`, a demo page, the README,
  `LICENSE`, `LICENSING.md`, `NOTICE` and `SHA256SUMS`.

## [imagefx 0.1.0] - 2026-12-10

The second module: colour quantisation, dithering and a streaming
animated-GIF encoder written from scratch in Rust, as a 78 KB WebAssembly
module (30 KB gzipped) with a dependency-free JavaScript loader. Made for
LimeKit's Video to GIF and GIF Maker, replacing FFmpeg's 10 MB there.

### Added

- Palette quantisation to 2 to 256 colours in Oklab: variance-minimising
  splits (Wu's criterion on the actual colours) refined by k-means with
  Orchard's exact nearest-colour search; exact palettes for images with
  few colours; a global palette over many frames or one per frame; a
  speed knob (1 to 10).
- Remapping with Floyd–Steinberg, Atkinson, Bayer 8x8, blue noise
  (void-and-cluster) or no dithering, at any strength, through a cached
  exact nearest-colour search; error diffusion guarded against speckles.
- Temporal stability for animations: pixels keep the colour on screen when
  it is within a tolerance (`quality`), so still areas do not shimmer and
  cost almost nothing.
- A streaming GIF89a encoder: frame by frame, per-frame delays in ms
  rounded without drift, loop count, transparency, disposal (pixels that
  turn transparent clear correctly), only the changed rectangle per frame
  with unchanged pixels written whichever way is smaller, identical frames
  merged, the smallest LZW code size per frame, and a trie-based LZW with
  deferred clear codes.
- Palette-exact GIFs from indexed frames (for pixel art).
- `imagefx.js`: `ImageFx.load`, `createGif` (RGBA frames: `observe`,
  `addFrame`, `take`, `finish`, zero-copy `frame()`), `createIndexedGif`,
  `quantize`, `remap`.
- On four 5-second 480x270 clips against FFmpeg's `palettegen` +
  `paletteuse`: files 8 to 26% smaller on three clips (the same on the
  fourth) with 0.5 to 2.7 dB more PSNR and a lower blurred CIEDE2000 on
  every clip (`crates/imagefx/README.md` has the
  table, with ImageMagick and gifenc); 0.4 to 0.65 s per clip as
  WebAssembly.
- `bench/gif/compare.mjs`: the comparison, run at test time against
  whichever of FFmpeg, ImageMagick, gifenc, gifski and gifsicle are
  installed.

## [barcode 0.1.0] - 2026-12-10

The first module: a one-dimensional barcode decoder written from scratch in
Rust, as a 70 KB WebAssembly module (29 KB gzipped) with a dependency-free
JavaScript loader.

### Added

- Decoding of EAN-13, EAN-8, UPC-A, UPC-E, Code 128 (GS1-128 flagged, FNC1
  as GS, FNC4 as Latin-1), Code 39, ITF (ITF-14 included) and Codabar from
  RGBA or grayscale pixels, with check digit validation where the symbology
  has one, and two agreeing scan lines required where it has none.
- Any rotation and upside-down codes (a structure-tensor locator finds each
  code's angle before reading), several codes per image, codes cropped
  tight to the picture's edge.
- Robust to blur up to about half a module, noise, low contrast, uneven
  light, perspective and heavy print gain: per-edge adaptive thresholds,
  edge-to-similar-edge matching, print-gain correction from the guards, and
  bars and spaces classified apart.
- `barcode.js`: `BarcodeReader.load`, `decode` (ImageData, RGBA or gray),
  `frame`/`decodeFrame` for zero-allocation camera loops, options `formats`,
  `tryHarder`, `gray`; results in the `DetectedBarcode` shape (`rawValue`,
  `cornerPoints`, `boundingBox`) as well as `text`, `bytes`, `gs1`, `lines`.
- 98.2% of 3,520 synthetic camera-like images read across eleven
  conditions (zxing-cpp 3.2.2: 58.7% of the same in its default mode),
  94.7% of zxing-cpp's own 95 sample photographs of these formats
  (zxing-cpp: 100%); a 1280x720 frame in 3 to 7 ms in node.
  `crates/barcode/README.md` has the tables.
- Release zip with `barcode.wasm`, `barcode.js`, a demo page, the README,
  `LICENSE`, `LICENSING.md`, `NOTICE` and `SHA256SUMS`.
