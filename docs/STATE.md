# Project State

Where limetools is right now. Every entry carries the date it was written.
Update this file in the same commit as the change it describes.

## Now

- 2026-12-10: **barcode 0.1.0**, the first module (`crates/barcode`,
  `wasm/barcode`). A 1D decoder written from scratch for LimeKit's Barcode
  Scanner in browsers without `BarcodeDetector`. Not yet wired into
  LimeKit; the owner does that separately from the release zip.
  - Method: a structure-tensor locator finds each code's angle; lines along
    it are sampled with three samples across; edges come from a zigzag
    with a noise- and contrast-adaptive threshold, placed between local
    envelopes; EAN/UPC and Code 128 are matched mostly on
    edge-to-similar-edge distances with a print-gain correction from the
    guards; Code 39, ITF and Codabar classify bars and spaces apart; weak
    symbologies need two agreeing lines; a line that reads nothing is read
    again with a stricter threshold.
  - Measured: 98.2% of 3,520 synthetic images (zxing-cpp 3.2.2 58.7% on
    the same), 94.7% of zxing-cpp's 95 sample photos (zxing-cpp 100%), 5
    wrong results in the synthetic set (zxing-cpp 57). 1280x720 frames in
    3.4 to 6.8 ms as WebAssembly in node (2.9 to 4.9 native); 20 to 28 ms
    with `try_harder`. zxing-cpp is three to five times faster per image.
  - Module 70,193 bytes, 29,392 gzipped, budget 74,000, opt-level `"s"`
    (measured against `"z"`, 2 and 3: `wasm/barcode/README.md`).
  - Known gaps, in order of what real photos showed: ITF on very short
    images and 4-digit ITF; codes on curved surfaces; blur past 0.6 module;
    no add-ons, Code 93, DataBar, inverted codes.
- 2026-12-10: Repository set up after Sublime's conventions: AGPL-3.0-or-later,
  a Cargo workspace (`crates/<module>`, `wasm/<module>`), a dependency-free
  JS loader per module, CI (fmt, clippy, docs, tests on three OSes, a
  decode-rate floor, wasm build with smoke test and size budget), per-module
  release tags `<module>-v<version>` building a zip with `SHA256SUMS`.

## Next

See `docs/ROADMAP.md`: `qr`, then a barcode encoder, then the Pixel Studio
modules (upscalers, RotSprite).
