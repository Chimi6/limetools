# Project State

Where limetools is right now. Every entry carries the date it was written.
Update this file in the same commit as the change it describes.

## Now

- 2026-12-10: **hash 0.1.0** (`crates/hash`, `wasm/hash`). MD5, SHA-1,
  SHA-224, SHA-256, SHA-384, SHA-512 and CRC-32 written from scratch for
  LimeKit's Hash Generator: streaming, several algorithms in one pass
  (16 KB tiles kept in cache), one-shot functions, and a zero-copy input
  buffer. LimeKit adopts it from the release zip in the same change.
  - Method: unrolled rounds with renamed variables, round-independent
    terms added first, additive forms of MD5's G and SHA-1's Maj, SHA-2's
    Maj reuse, schedules in a 16-word ring; CRC-32 by slicing-by-16 with
    tables built at run time.
  - Measured (64 MB, 1 MiB updates): Firefox 162 MD5 842, SHA-1 727,
    SHA-256 358, SHA-384/512 516/516, CRC-32 2560 MB/s; node 26 846 / 758 /
    358 / 537 / 2671. LimeKit's TypeScript was 100 / 83 / 71 / 55 in Firefox
    and 338 / 258 / 204 / 96 in node. Web Crypto's one-shot SHA-256 stays
    faster (1422 in Firefox, SHA instructions) and SHA-1/384/512 about even.
  - A SIMD schedule was +13% for SHA-256 only and is not shipped (the
    module runs without SIMD); `opt-level` 3 was within 2% of `"s"`.
  - Module 25,130 bytes, 9,440 brotli, budget 27,000: the wasm crate is
    `no_std` with a trapping panic handler and a small size-class
    allocator (std's panic formatting and dlmalloc were 13 KB).

- 2026-12-10: **imagefx 0.1.0** (`crates/imagefx`, `wasm/imagefx`): colour
  quantisation, dithering and a streaming animated-GIF encoder for
  LimeKit's Video to GIF and GIF Maker (taking them off FFmpeg) and, later,
  Pixel Studio's GIF export (palette-exact indexed frames are supported
  now; Pixel Studio itself is unchanged).
  - Method: histogram at full precision (exact means when reduced);
    palette in Oklab by variance-minimising splits then k-means with
    Orchard search; remapping through a 64³ cell cache with
    Floyd–Steinberg, Atkinson, Bayer or blue noise, error diffusion damped
    against speckles; temporal stability (keep the colour on screen when
    within `quality`'s tolerance); encoder writes only changed
    rectangles, unchanged pixels as transparent or as colour (smaller
    wins), merges still frames, clears with disposal 2, trie LZW with
    deferred clear.
  - Measured (`bench/gif/compare.mjs`, four 5 s 480x270 clips): 8 to 26%
    smaller than FFmpeg's palettegen/paletteuse on three (same size on
    the fourth) with 0.5 to 2.7 dB more PSNR and lower blurred CIEDE2000; 0.4 to 0.65 s a clip as
    WebAssembly under node. ImageMagick is a little smaller on two clips,
    with worse CIEDE2000 on all four, three times slower and unable to
    write 15 fps delays.
  - Module 78,378 bytes, 30,466 gzipped, budget 90,000; `opt-level "s"`
    (`3` and `+simd128` measured, no gain).
  - Known gaps: one-bit transparency only (no PNG-8 alpha quantiser yet),
    no resampling, no lossy LZW.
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
