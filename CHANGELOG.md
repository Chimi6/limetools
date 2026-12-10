# Changelog

All notable changes to limetools, by module. Newest first. Follows the Keep
a Changelog layout, with one heading per module release
(`## [<module> <version>] - <date>`), which is what the release notes are
cut from. Every change a user can see adds a line under Unreleased.

## [Unreleased]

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
