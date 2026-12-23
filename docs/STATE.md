# Project State

Where limetools is right now. Every entry carries the date it was written.
Update this file in the same commit as the change it describes.

## Now

- 2026-12-22: **table 0.2.0** (branch `table-join`, not yet released):
  `join.rs` (`Check`, `Join`, `Stack`) and `group.rs`, for batch 3 of
  LimeKit's Data Studio.
  - Tested against plain twins: joins by text, number, date and two keys in
    each way to compare and to keep, 140,000 rows by 70,000; stacks;
    groups, date parts and columns across; 40,000 option lists with changed
    bytes in the smoke test.
  - Measured (node, a million rows): counted join with 100,000 keys 378 ms,
    the join 72 ms, group by city 68 ms, by 981,025 emails 158 ms.
  - Module 380,183 bytes, 150,534 gzipped, 125 KB brotli, budget 385,000:
    past the 120 KB brotli LimeKit's plan hoped for.
  - Not in it, though that plan had them in 0.2.0: `readJson`, `compute`
    (formulas) and `format`.

- 2026-12-22: **table 0.1.0** (`crates/table`, `wasm/table`, branch `table`,
  released): the engine of LimeKit's Data Studio (its
  `docs/plans/2026-12-22-data-studio-plan.md`, §5 to §10).
  - Text is kept as read; types are readings beside it. Columns in chunks
    of 65,536 rows (dictionary, plain, or sparse), tables as shared columns
    and a list of rows, long work as jobs.
  - Measured (node 26, busy machine): a million rows of 12 columns, 118 MB,
    read in 0.6 s, guessed in 0.15 s, held in 100 MB; table in
    `crates/table/README.md`.
  - The text weights are made by LimeKit (`src/lib/data/collate.ts`);
    `tests/fixtures/*.tsv` are shared with it: change both copies.
  - Module 328,935 bytes, 131,782 gzipped, 111 KB brotli, budget 335,000.

- 2026-12-22: **pdf 0.3.0** (branch `pdf-forms`, not yet released): forms
  and bookmarks.
  - `carry` (both builds): the field tree rebuilt around copied widgets,
    names and fonts merged, bookmarks and named destinations; duplicated
    and removed pages. `forms` and `look` (the full build): reading,
    setting, drawing, flattening.
  - Measured: every form of the corpus (184 files with fields, 1,376
    fields) filled in, saved, copied and flattened (`tests/forms.rs`);
    `bench/pdf/forms.mjs` and `.py`: pypdf reads back 1,302 of 1,304
    values, pdftotext finds 786 of 788 on the flattened pages (the other
    two boxes are one point wide), no field left in any file; 100,000
    damaged forms without a panic, the slowest 0.5 s.
  - Core 516,222 bytes, 177.5 KB brotli (was 158.5): `carry` is most of
    it. Full 958,047 bytes, 304 KB brotli (was 253). Budgets 540,000 and
    1,000,000.
  - Known gaps: no incremental save, so a change ends a signature; Arabic,
    Hebrew and Indic text is not shaped and so reported as missing;
    fields are not made, only filled; a stream with an `/Identity` crypt
    filter in an encrypted file is still copied wrongly (as in 0.2).

- 2026-12-21: **imagefx 0.3.0** (branch `imagefx-gif`, not yet released):
  lossy LZW and per-frame palettes of only what changes, for LimeKit's GIF
  Compressor and GIF Splitter.
  - `LossyLzw` (`lzw`): a depth-first search of the string table for the
    longest string within a distance of the pixels wanted; the table as
    linked lists of children. Bounded per pixel, error not diffused.
  - Measured (75 frames of 480x270, bytes at lossy 0 / 30 / 60 / 100):
    mandelbrot 3,912,361 / 2,129,214 / 1,363,797 / 980,085; testsrc2
    799,388 / 751,865 / 654,532 / 530,690; the synthetic clip 3,362,610 /
    2,105,913 / 899,440 / 533,638. 1.2 to 3 times the time of lossless, on
    a busy machine.
  - Module 173,763 bytes, 67,530 gzipped, budget 175,000 (1.2 KB left:
    the next feature needs the budget raised).

- 2026-12-21: **audio 0.3.0**: spectral edits (`spectral`) and
  spectrograms (`spectrogram`) in Rust for LimeKit's Audio Studio,
  replacing its TypeScript (`studio/audio/spectral.ts`,
  `lib/spectrogram.ts`) with the same maths and bytes.
  - `spectralMask` (with `range` for a span from only the input around
    it, identical to that part of the whole), `spectralSpan`,
    `spectrogramBuilder` with `columns(channels, start, end)` to recompute
    a span byte for byte, `spectrogram`.
  - Measured (`wasm/audio/bench-spectral.mjs`, node 26, 44.1 kHz stereo):
    one box over 4 min 261 ms against the TypeScript's 1,787 (1.5e-8
    RMS); a 2 s box's span 2 ms against 42; spectrogram of 4 min 160 ms
    against 1,008, of an hour 1,144 against 8,354, 0.04 % of cells one
    step off (f32 against f64 at a byte's edge).
  - The FFT's passes in SIMD128 intrinsics (`simd.rs`; the first pass as
    4 × 4 transposes): 2048 points in 5.5 µs, was 7.4, which speeds the
    vocoder and the denoiser too. The audio tests also pass built for
    wasm32 with SIMD (run under node's WASI).
  - Module 203,255 bytes, 76,286 gzipped, budget 215,000.
  - Known gaps: mono costs what stereo does in the mask (an empty
    partner in each transform); no progress callback inside one block of
    the mask (2^19 frames).

- 2026-12-10: **imagefx 0.2.0**: PNG and APNG writing, GIF, PNG and APNG
  reading, our own DEFLATE both ways; for Pixel Studio's animation import
  and export (off UPNG.js, gifenc, gifuct-js).
  - The codecs (`gif`, `lzw`, `gifdec`, `png`, `pngdec`, `deflate`,
    `inflate`, `decode`) are TEMPORARY(sublime), reached only through
    `imagefx::codec`: Sublime will own GIF and APNG (owner's decision,
    2026-12-10) and imagefx keeps the editor side. The JavaScript API stays
    when they move.
  - Measured (`bench/anim/compare.mjs`, five sprites at 1x and 4x): APNG
    effort 6 -4.5% bytes and 2.5x faster than UPNG.js, effort 9 -13.7%;
    sprite sheets -13.8% at 3.2x faster, -30.6% at effort 9; indexed GIF
    -10.5% and 1.1x gifenc; APNG decode 1.5x UPNG.js, GIF decode 2.9x
    gifuct-js. Pillow agrees with all 18 of our files and we with all 23
    of Pillow's and ImageMagick's.
  - Module 160,374 bytes, 62,703 gzipped, budget 175,000.
  - Known gaps: effort 9 is ten times slower than effort 6; 16-bit PNG is
    read rounded and never written; the APNG writer holds every frame.

- 2026-12-10: **pdf 0.2.0**: true redaction and compression without
  rasterising, on a content-stream interpreter (`interp`, `content`,
  `fonts`), with text extraction by position (`text`), redaction
  (`redact`), scrubbing (`scrub`), compression (`compress`), image
  samples (`raster`) and a coefficient-level JPEG transcoder (`jpeg`).
  - Measured: 9 hand-written redaction fixtures and the corpus (1,616
    files: text on 4,870 pages, a box redacted on 1,959, no glyph left
    under a box, everything reopens; 187 pages left for flattening, 116
    of them JBIG2 or CCITT scans). tracemonkey: 465 matches of three terms
    on 14 pages redacted in 157 ms (node), none left in pdftotext, a qpdf
    --qdf raw grep or our extractor, 7,827 of 7,828 other words still
    text. Compression: tracemonkey 992 to 786 KB lossless (qpdf 848, gs
    /ebook 686); a 200 dpi scan 10.6 MB to 5.9 / 3.2 / 1.7 MB at light /
    balanced / strong against 6.7 / 3.8 / 2.2 MB rasterised at the same
    settings; lossless JPEG re-coding takes 5% off scans that qpdf and
    Ghostscript leave as they are.
  - Module 761,612 bytes, 310,931 gzipped, 253 KB brotli (0.1.0: 450 KB),
    budget 790,000.
  - Next: CCITT and JBIG2 decoders (scans under a box are flattened
    today), Type1 to CFF and font subsetting in compression, then the move
    onto Sublime's `sublime::pdf` facade.

- 2026-12-10: **barcode 0.3.0: the encoder** (`crates/barcode/src/encode`,
  `wasm/barcode/src/encode.rs`, `wasm/barcode/barcode-encode.js`). QR
  codes and the eight 1D formats written from scratch for LimeKit's QR
  Generator, Bulk QR and a new Barcode Generator, replacing
  qr-code-styling; the test kit's QR encoder promoted and rebuilt on it.
  - Method: exact segmentation by a seven-state shortest path in whole
    bits (brute-force checked); Reed-Solomon from a log-form generator;
    masks scored by the standard's penalties with early exit; module kinds
    in the matrix. Code 128 by a shortest path over code sets
    (brute-force checked).
  - Builds: `barcode.wasm` unchanged (123,562 bytes; the encoder compiled
    in made the decoder 335 bytes larger, so it is a feature the decoder
    build leaves off); `barcode-encode-qr.wasm` 24,702 (11,881 gzipped);
    `barcode-encode-1d.wasm` 19,954 (9,061). One build with both encoders
    would be 38 KB; the QR build started at 58 KB (inlined bit writer 4 KB,
    a sort 3 KB, std 13 KB before `no_std`).
  - Measured: zxing-cpp 3.2.2 reads all 680 symbols of `encode_set`; under
    node 26 a symbol takes 52 µs (URL) to 3.1 ms (version 40), 5 to 18 times
    faster than qrcode-generator 2.0.4 and Nayuki 1.8.0; version 6 where
    they need 9 on mixed digits and text. Size: 13.9 KB gzipped with its
    loader, against 14.1 for qr-code-styling, 7.6 for qrcode-generator and
    4.0 for Nayuki: larger than a bare JavaScript encoder (about 5 KB of
    it is Rust's panic and allocator code).
  - Known gaps: no Micro QR or 2D formats besides QR; no automatic
    structured-append splitting; Kanji needs the host's Shift JIS map and
    is off with an ECI.

- 2026-12-10: **audio 0.1.0** (`crates/audio`, `wasm/audio`). Audio DSP
  written from scratch for LimeKit's Audio Speed and Audio Volume, which
  used FFmpeg (a 10.2 MB download) for `atempo` and `loudnorm`, and for its
  Audio Studio.
  - Time-stretch: WSOLA (default) and a phase vocoder; pitch shift;
    resampler; BS.1770-4 / R128 meter with true peak; limiter and
    normalisation; gain, fades, peaks. All streaming.
  - Measured (crates/audio/README.md): EBU Tech 3341/3342 synthesised
    cases within ±0.1 LU (range ±0.2); FFmpeg ebur128 agreement within
    0.04 LU on real files; normalisation lands on -14.0 LUFS where FFmpeg's
    single-pass loudnorm lands on -12.3; resampler 137 dB SNR (swresample
    default 63, soxr 90 at 44.1 → 48 kHz); WSOLA closest to the input of
    four stretchers by our spectral distance (4.39 dB mean against atempo
    4.94, our vocoder 5.20, Rubber Band R2 5.67), exact lengths (atempo off
    by up to 2,896 samples), pitch within 0.01 cent.
  - Speed: three minutes of stereo to 1.5× in 99 ms (WSOLA) or 522 ms
    (vocoder) in Firefox 162, normalised in 505 ms; the JavaScript spike
    took 4.2 s.
  - Module 147,268 bytes, 55,977 gzipped, 47.5 KB brotli (the module map
    estimated 35 KB brotli; two stretchers and opt-level 3 are the
    difference), budget 160,000. SIMD128 via `wasm/audio/rustflags`.
  - Known gaps: no formant preservation; WSOLA doubles attacks slightly
    when slowing down; the vocoder softens attacks (93 ms frames).

- 2026-12-10: **pdf 0.1.0** (`crates/pdf`, `wasm/pdf`), PDF editing to
  replace pdf-lib in LimeKit. Built on Sublime 1.1.4 by git tag (its object
  parser, filters, DEFLATE, font subsetter, PNG/JPEG readers, AFM tables);
  a small temporary layer (`cos::xref`, `cos::write`, the reading half of
  `crypt`, marked `TEMPORARY(sublime)`) until Sublime's `sublime::pdf`
  facade lands after its 1.2.0.
  - Measured: 1,624 of 1,679 pdf.js and qpdf test files round-trip with
    pages, boxes and rotation intact (29 refused cleanly, 26 need unknown
    passwords); outputs pass `qpdf --check` and extract the same text with
    poppler, apart from inputs poppler reads worse than our repair
    (`bench/pdf/known.txt`). Against pdf-lib 1.17.1: 300-page load+save
    14 ms vs 900 ms (node), 29 ms vs 3,225 ms (Firefox); 778-page merge
    42 ms vs 1,002 ms.
  - Module 450 KB, 159 KB brotli (pdf-lib 166 KB), budget 470,000.
  - Next: true redaction and recompression (0.2), the move onto Sublime's
    facade.
- 2026-12-23: **vision 0.2.0**, on the branch `vision-0.2`, not released:
  `Person`, `Faces`, `Mesh` for LimeKit's Photo Booth, six more operators
  and named outputs in the file format (0.1.0's files still load). Compared
  with MediaPipe 1.5 on the same pixels, and measured on 4,200 faces of
  every skin tone: worse for the darkest skin in dim, noisy light
  (`crates/vision/README.md`). 133 KB; person 4 ms, faces 19, mesh 10.
- 2026-12-23: **vision 0.1.0** (`crates/vision`, `wasm/vision`), released:
  press on a thing, get its mask, for
  LimeKit's Sticker Cutout. MagicTouch v1 on matte's kernels, weights
  format version 2 (a file states no sizes to take on trust), a converter
  from TensorFlow Lite. 86 KB; about 0.11 s a press on one thread. `matte`
  unchanged, its modules checked to be byte for byte those of 0.1.0.
- 2026-12-10: **matte 0.1.0** (`crates/matte`, `wasm/matte`): our own
  neural-network runtime for LimeKit's Background Remover, running IS-Net
  from IMG.LY's fp16 weights (converted by `wasm/matte/convert.mjs` at
  LimeKit's build; no weights in this repository).
  - Method: NHWC with zero borders, Winograd F(4,3) for 3x3 stride-1
    convolutions and an implicit GEMM for the rest on one 4x8 SIMD128
    micro-kernel, fused concatenations, a lifetime-planned arena, fp16
    weights packed per layer, a spin-then-sleep thread pool on
    `wasm32-wasip1-threads` with a one-thread `wasm32-unknown-unknown`
    fallback.
  - Measured: 2.4 to 3x faster than onnxruntime-web 1.21 at 1/4/8 threads
    in Firefox 162 and Chrome 158; masks within 2/255 of IMG.LY's pipeline
    on 24 pictures; 392 MB of wasm memory at 1024 x 1024.
  - Modules 174 KB (threads) and 125 KB (one thread), opt-level 3.
  - Next: a WebGPU backend (WGSL kernels on the same plan and format);
    fp16 activations to halve the arena; relaxed-SIMD FMA where engines
    have it; a smaller model of our own (LimeKit's plan, Phase 2).
- 2026-12-10: **barcode 0.2.0: QR codes in the barcode module**, and 1D
  codes printed light on dark. One `decode` call reads 1D and QR; LimeKit
  drops qr-scanner for it.
  - Decision: QR joined `barcode` rather than a `qr` module. Measured: the
    merged module is 123,566 bytes (52,874 gzipped); the same code with
    the 1D pass cut out is 80,115 (34,993), so two modules would be 64 KB
    gzipped, two calls and two grey conversions per frame, against 53 KB
    and one of each.
  - Method (`crates/barcode/src/qr`): block thresholds kept for sampling;
    finder runs in both polarities tested on like-edge distances, checked
    across, outlined by 64 rays and four fitted sides; the corner finder
    chosen by its own sides; the size from version information read in
    the finders' frames, else counted timing patterns; a least-squares
    homography over every known point, a cheap timing test against false
    triples, alignment patterns found nearest-first with local fits, and
    per-cell sampling for large symbols; a per-symbol threshold with
    confidences; Reed-Solomon with erasures; mirrored by transposing.
  - Measured: synthetic QR set 91.0% of 600 with no wrong result
    (zxing-cpp 3.2.2 default 87.3%, quirc 16.7%, qr-scanner 1.4.2 32.5%);
    zxing-cpp's 136 QR sample photos 88.2% (zxing-cpp 91.2%, quirc 47.1%,
    qr-scanner 69.1% with 10 wrong); 1D synthetic 98.4% of 3,840 (new
    inverted condition 100%), samples unchanged at 94.7%. 1280x720 frame
    with one QR code, every format on: 12.8 ms as WebAssembly in node,
    10.1 native; QR alone 6 to 7 ms.
  - Known gaps: no Micro QR, rMQR or QR Model 1; blur past 0.6 module (no
    decoder compared reads it); QR below version 7 on curved surfaces;
    extreme perspective where the far finders cannot be outlined.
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

See `docs/ROADMAP.md`: Micro QR, then a barcode encoder, then the Pixel Studio
modules (upscalers, RotSprite).
