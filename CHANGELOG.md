# Changelog

All notable changes to limetools, by module. Newest first. Follows the Keep
a Changelog layout, with one heading per module release
(`## [<module> <version>] - <date>`), which is what the release notes are
cut from. Every change a user can see adds a line under Unreleased.

## [Unreleased]

## [vision 0.3.0] - 2026-12-24

Printed text on a page, for LimeKit's Document Scanner. 194 KB (73 KB
gzipped); budget 200,000. Everything of 0.2.0 as before, with the same
answers.

- `loadText`, `text`, `textStep`, `textLines`: the lines of a page in reading
  order, each word with its place, and how sure the reader was of the page.
  Latin letters. A page of A4 at 200 dots an inch takes 1.5 s, one thread.
- `convert-text.mjs`, a new file of the release: PP-OCRv6 tiny (ONNX) to the
  module's format, cut to Latin letters: 0.86 MB to find, 1.16 MB to read.
- The format gains GELU, hard sigmoid, strides of 2 down and 1 across,
  padding by half the kernel, repeating, mean over windows, and the largest of
  neighbours; a network runs at any size (`Net::sized`, `Runner::resize`).
  Files of 0.1.0 and 0.2.0 still load.

## [vision 0.2.0] - 2026-12-23

People and faces in live video, for LimeKit's Photo Booth. 133 KB (54 KB
gzipped); budget 145,000. `picture` and `press` as before, with the same
masks to the byte (24 photos).

- `person`: a mask of the people in a frame, 4 ms. `faces`: where faces are,
  with one or both of two networks, near and far. `mesh`: 478 points on a
  face and where to look for it in the next frame, 10 ms.
- Pixels are kept in memory that is only ever made larger: from frame to
  frame nothing of a frame's or a network's size is allocated. `null` for a
  picture means the pixels of the call before.
- `convert.mjs` reads MediaPipe's selfie segmenter, BlazeFace (both ranges)
  and Face Mesh V2: hard swish, PReLU, 2 x 2 pooling and transposed
  convolution, channels of zeros, several outputs. Files of 0.1.0 still load,
  and MagicTouch converts to the same bytes.
- Where faces are found less well, and for whom: `crates/vision/README.md`.

## [vision 0.1.0] - 2026-12-23

A new module: press on a thing in a picture, get its mask. For LimeKit's
Sticker Cutout. 86 KB (35 KB gzipped); budget 90,000.

- `Vision`: `loadPress`, `picture`, `press`. One thread, SIMD, about 0.11 s
  a press on a desktop, 46 MB of working memory.
- `convert.mjs`: MagicTouch v1 (Google, Apache-2.0) from TensorFlow Lite to
  version 2 of the weights format, fp16 weights copied bit for bit.
- The reader checks every index and size of a network file and bounds the
  memory and arithmetic it can ask for.
- `matte` is not changed: its modules are the same to the byte.

## [table 0.2.0] - 2026-12-22

Two tables brought together, and one summed up. For LimeKit's Data Studio.
380 KB (151 KB gzipped, 125 KB brotli); budget 385,000. Everything of 0.1.0
works as before.

### Added

- `joinCheck`: what a join would do, counted before it is done: rows that
  match, that do not, that have no key, keys that repeat on the other side,
  and how many more rows would match without regard to case and outer
  spaces, or with `00123` read as 123.
- `join`: columns of another table for the rows that match, by one key or
  several; every row, only those with a match, only those without, or all
  of both; the first match or a row for each, refused past a limit before
  it is made.
- `stack`: other tables' rows under one's own, columns paired by the host,
  with a column that says where each row is from.
- `group`: rows, filled cells, exact sums, averages, smallest, largest,
  different values and unreadable cells for each key, by parts of dates
  too, and across (a pivot table) with totals taken from the rows.

## [table 0.1.0] - 2026-12-22

A new module: tables of millions of rows, for LimeKit's Data Studio. 329 KB
(132 KB gzipped); budget 335,000.

### Added

- A streaming CSV reader into columns, a sniffer (separator, title rows,
  header), and writers for CSV and JSON. A file that quotes only where
  needed, or everywhere, comes back byte for byte.
- `writeSheet`: the rows of an Excel worksheet with typed cells that show
  what the file showed (decimals, grouping, currency), codes left as text.
- Text kept as read, with numbers (exact decimals), dates, dates and times
  and yes/no as readings beside it; guessing over every row, with the cases
  to ask about marked.
- Filter, stable sort (text by the browser's collation, through weights),
  different values, remove copies, replace, trim, split, merge, fill, edit
  cells, drop rows, summaries, find; each a job done a piece at a time.
- `table.js`, `Program` for conditions, a memory limit that ends in an
  error.

## [pdf 0.3.0] - 2026-12-22

Forms: filled in, drawn, flattened, and no longer lost when pages are
copied; and bookmarks that come along. For LimeKit's Fill PDF Form, Merge,
Split, Organize and PDF Studio.

### Added

- `form()` (the full build): every field shown on a page with its kind,
  value, options, flags, places and Tab order; what a script would make of
  it (never run); XFA, signatures, broken field trees put right.
- `setField(id, value)`: text, options or a widget to turn on, written
  into the field and into the appearance of every widget that shows it:
  the field's font, size (fitted to the box when it says 0), colour,
  alignment, comb cells, wrapped lines, lists, borders, background and
  turned text. Characters the form's font lacks (an embedded subset has
  only some) come from the standard font nearest to it or from
  `setFormFonts`; what none has is reported, as is text cut off by its box.
- `drawFields()` and `flattenForm()`: a form as plain page content, with no
  field, script or value left.
- `extras()` (both builds): bookmarks, fields, attachments, signatures,
  scripts, XFA.
- `copyBookmarks(source, { under })` and `carried()` (both builds).

### Changed

- `copyPages` brings the form fields of the pages: the field tree without
  the widgets left behind, the form's defaults and fonts, calculation
  order; a field whose name another document's field has gets a new one
  (`name (2)`). Signed signatures become pictures of themselves. Named
  destinations of links become explicit. Pages copied one call at a time
  keep their links to each other.
- A page duplicated gets annotations of its own; its fields are one field
  shown twice. A page removed takes its fields and bookmarks along on save.
- `pdf-core.wasm` is 516 KB, 214 KB gzipped, 177.5 KB with brotli (was 450,
  190, 158.5); `pdf.wasm` 958 KB, 379 KB gzipped, 304 KB with brotli (was
  762, 311, 253). Budgets 540,000 and 1,000,000.

### Fixed

- ZapfDingbats widths (`widthOfTextAtSize`, and text positions in fonts
  without `/Widths`), which were one width for every glyph.

## [imagefx 0.3.0] - 2026-12-21

Lossy GIF compression, written from scratch, for LimeKit's GIF Compressor.
The module is 174 KB (68 KB gzipped), was 160 KB; budget 175,000. Without
the new option, and with one palette for the whole GIF, files are byte for
byte those of 0.2.0.

### Added

- `lossy` (0 to 200) in `createGif` and `createIndexedGif`: the LZW coder
  writes near colours where they make longer strings, and pixels keep what
  is on screen where that is near enough. No written pixel is more than
  0.3 x `lossy` levels from the palette colour it should have. A frame
  whose exact pixels compress as well is written exactly. Three 5 s
  480x270 clips at 60: 35%, 82% and 27% of the lossless size.
- C ABI: bits 8 to 15 of `flags` in `anim_new` and `gif_new`.
- `AnimOptions::lossy`, `GifEncoder::set_lossy`; `gifbench --lossy`.

### Changed

- `palette: "per-frame"` builds each frame's palette from only the pixels
  that change in it: smaller files, and exact for a GIF with more than 256
  colours on screen that never adds more than 255 in one frame.

## [audio 0.3.0] - 2026-12-21

Spectral edits and spectrograms in Rust, for LimeKit's Audio Studio,
replacing its TypeScript (`studio/audio/spectral.ts`, `lib/spectrogram.ts`)
with the same maths and bytes, 6 to 7 times faster on whole files. The
module is 203 KB (76 KB gzipped), was 166 KB; budget 215,000.

### Added

- `spectralMask(channels, sampleRate, edits, { range, fftSize })`: boxes
  `{ fromFrame, toFrame, loHz, hiHz, gainDb, feather, on }` removed
  (`gainDb` -120), turned down or boosted by an STFT mask: periodic Hann
  at a quarter hop, raised-cosine feather in time and frequency, only the
  frames a box touches transformed, every other sample the input's bit for
  bit. Within 1.5e-8 RMS of the TypeScript. With `range: [start, end]`
  only that span is computed, from only the input around it, identical to
  that part of the whole result. `spectralSpan(frames, sampleRate, edits)`
  is the span edits reach. Four minutes of stereo under one box in 0.26 s
  (TypeScript 1.8 s); a 2 s box's span in 2 ms.
- `spectrogramBuilder({ channels, sampleRate, expectedFrames, fftSize,
  hop, maxColumns })` and `spectrogram(channels, sampleRate, …)`: the
  Audio Studio's layout and byte cells (-140 dB floor, a full-scale sine
  reads 0 dB), streaming; `p.columns(channels, startFrame, endFrame)`
  recomputes just the columns a span reaches, byte for byte as a rebuild.
  Four minutes of stereo in 0.16 s, an hour in 1.1 s (TypeScript 1.0 s
  and 8.4 s). `defaultFftSize` and `cellDb` in `audio.js`.
- C ABI: `spectrogram_new`, `spectrogram_info`, `spectrogram_data`,
  `spectrogram_touched`, `spectrogram_span`, `spectrogram_span_ptr`,
  `mask_input`, `mask_edits`, `spectral_mask`, `mask_output`,
  `spectral_span`.
- `wasm/audio/bench-spectral.mjs`: both against LimeKit's TypeScript in
  node, with their parity.

### Changed

- The FFT's passes are written in SIMD128 (the first pass as 4 × 4
  transposes, which LLVM did not vectorise): a 2048-point transform takes
  5.5 µs, was 7.4 µs, so the vocoder and the denoiser are faster too
  (smoke test: vocoder 1.5× 481 → 396 ms, denoise 1.42 → 1.20 s).

## [audio 0.2.0] - 2026-12-10

Silence detection and noise reduction, written from scratch, for
LimeKit's Silence Remover and Noise Reduction tools. The module is
166 KB (63 KB gzipped), was 147 KB; budget 175,000.

### Added

- `levels` / `levelMeter`: a level envelope (dBFS RMS of the loudest
  channel per window, 10 ms by default), streaming.
- `findSilences` / `silences`: silent spans from the envelope: threshold,
  minimum length, padding next to sound; leading and trailing silence
  unpadded at the file's ends.
- `denoise` / `denoiser`: spectral-gate noise reduction from a noise
  profile (a range of the input or separate audio): per-bin thresholds
  from the profile's mean and spread, a soft knee, gains smoothed across
  neighbouring bins, a 60 ms release, channels linked; exact length and
  transparent at 0 dB. A tone in white noise at 13 dB SNR comes out at
  23 dB (12 dB reduction) or 28 dB (24 dB); three minutes of stereo in
  about 1.5 s.
- `Processor.run(…, { profile: true })` (flag 8 in the C ABI) feeds a
  denoiser's profile.

## [pdf 0.2.1] - 2026-12-10

A core build for the tools that do not read page content, so LimeKit's
Merge, Split, Rotate and the other page tools stop downloading the
interpreter and the JPEG codec.

### Added

- `pdf-core.wasm`: load, save and repair, page operations, drawing (text
  in standard and embedded fonts, images, paths, opacity), metadata,
  encryption and object streams; 450 KB, 190 KB gzipped, 158.5 KB with
  brotli, the size of 0.1.0. `pdf.wasm` (762 KB, 253 KB with brotli)
  stays the full build. The crate's default feature `full` gates the
  content modules; `wasm/pdf/build.sh` builds both.
- `loadPdf({ full, base, read })` in `pdf.js`: the core by default, the
  full build with `full: true`, each loaded once; `pdf.full`; `BUILDS`.
  On the core the content methods throw a `PdfError` with code
  `needs-full`.
- CI: the smoke test runs against both builds, each with its own size
  budget (`size-budget-core`: 470,000); the crate's tests, clippy and the
  corpus round trips also run without `full`.

### Changed

- `copyPages` between documents of different modules throws a `PdfError`
  (`bad-handle`) instead of using a wrong handle.

## [imagefx 0.2.0] - 2026-12-10

Animated PNG and PNG writing, and GIF, PNG and APNG reading, written from
scratch, to take LimeKit's Pixel Studio off UPNG.js, gifenc and gifuct-js.
The file-format codecs are TEMPORARY(sublime): Sublime will own GIF and
APNG, and imagefx will use its codecs behind the same API.

### Added

- `createApng` / `encodePng`: lossless PNG and APNG (every pixel decodes to
  the exact RGBA given): palette with `tRNS` (1 to 8 bits), grey, RGB with
  a `tRNS` key, or RGBA, whichever holds the picture; a preferred palette
  order or an exact palette; indexed frames; per-frame delays; per frame,
  the best of three disposals and two blends; still frames merged; effort
  0 to 9. On Pixel Studio-like sprites against UPNG.js: effort 6 4.5%
  (APNG) and 14% (sprite sheets) smaller and 2.5 to 3.2 times faster;
  effort 9 14% and 31% smaller.
- `decode` / `openImage`: GIF, PNG and APNG to RGBA frames composited as
  browsers show them (all colour types and depths, Adam7, `tRNS`, APNG
  disposal and blending, GIF disposal 0 to 3, interlacing, local palettes,
  loop counts, comments), robust to truncated and damaged files, with a
  pixel limit; GIF raw frames (indices and palette). 1.5 times UPNG.js on
  APNG and 2.9 times gifuct-js on GIF.
- DEFLATE and zlib both ways (lazy matching, optimal parsing, cost-chosen
  blocks, package-merge Huffman codes).
- `bench/anim/`: the comparison with UPNG.js, gifenc and gifuct-js, and
  cross-checks with Pillow (our files decoded by Pillow, Pillow's and
  ImageMagick's decoded by us).
- `imagefx::codec`: the one door to the file formats.

### Changed

- The indexed GIF writer is about 30% faster (row-wise diff, reused
  buffers, an LZW table sized to the alphabet instead of 2 MB per GIF):
  faster than gifenc on Pixel Studio-like sprites, with 10.5% smaller
  files.
- The module is 160 KB (63 KB gzipped), was 78 KB; budget 175,000.
- `imagefx` depends on the workspace's `hash` crate (CRC-32).

## [pdf 0.2.0] - 2026-12-10

True redaction and compression that keeps pages as pages, on a new
content-stream interpreter, for LimeKit's Redact PDF, Compress PDF and
PDF Studio (which rasterised every affected page). The module is 762 KB,
311 KB gzipped, 253 KB with brotli (0.1.0: 450, 190, 159).

### Added

- A content-stream interpreter (graphics and text state, paths, clips,
  XObjects, inline images, marked content) and a font model (simple and
  composite fonts, encodings and `/Differences` through the Adobe Glyph
  List, ToUnicode, the Unicode, Shift_JIS and EUC CMaps and embedded
  CMaps, `/W` and `/W2`, Type3 matrices, core-font metrics).
- `pageText(i)`: every glyph with its text and its quad in page space,
  through form XObjects, and the page's text with spaces and line breaks;
  `findText(i, term)` (case and white space ignored, one box per line).
- `redactPage(i, boxes, options)`: glyphs under the boxes leave their
  text operators (a `TJ` adjustment of their exact advance keeps the rest
  of the line in place and selectable), image pixels under them are
  blanked (JPEGs in the DCT domain, every other block kept bit for bit,
  CMYK included; other images losslessly), paths inside them removed (or
  every path they touch), forms under them redacted in a copy,
  annotations and form fields under them removed with the page's
  thumbnail; the page is clipped outside the boxes and the boxes painted.
  Pages it cannot vouch for (JBIG2, CCITT or JPEG 2000 images under a
  box, unknown font metrics near one) are left unchanged and reported for
  flattening.
- `scrubText(terms)`: the terms out of the document information, XMP,
  bookmarks, form values, annotation contents and alternate texts.
- `compress(options | "lossless" | "light" | "balanced" | "strong")`:
  images resampled where the pages show them above the target DPI
  (Mitchell-Netravali), photographic ones stored as JPEG, flat ones as
  Flate with PNG predictors, JPEGs re-coded losslessly with optimal
  Huffman tables, streams deflated with the slowest search, duplicates
  merged, unused resources, thumbnails and piece info dropped. The
  tracemonkey paper: 992 KB to 786 KB lossless (qpdf 848 KB); a 14-page
  200 dpi scan: 10.6 MB to 3.2 MB at "balanced" against 3.8 MB from the
  rasterising compressor at the same settings.
- `viewTransform(i, extraRotation)`, `COMPRESS_PRESETS`, `findInText`,
  `lineBoxes`, `glyphBounds` in `pdf.js`.
- `bench/pdf/redact.mjs` (redaction checked with pdftotext, a qpdf --qdf
  raw grep and the module's extractor) and `bench/pdf/compress.mjs`
  (against the rasteriser, Ghostscript and qpdf); `tests/redaction.rs`
  fixtures and `tests/content_corpus.rs` over the corpus.

### Changed

- Size budget 790,000 bytes (was 470,000).

## [barcode 0.3.0] - 2026-12-10

The barcode module writes codes too: QR codes and the eight 1D formats it
reads, from scratch, as two encoder-only WebAssembly builds so a page that
only generates codes never fetches the decoder. Made for LimeKit's QR
Generator, Bulk QR and Barcode Generator, replacing qr-code-styling.

### Added

- `barcode::encode::qr`: QR codes, versions 1 to 40, levels L, M, Q, H.
  Segments chosen by an exact shortest path in whole bits (numeric,
  alphanumeric, byte, Kanji with a host-given Shift JIS map; ECI), checked
  against brute force; a version range or a fixed version, a fixed mask or
  the standard's penalties, `boost_ec`, binary input, explicit segments
  (FNC1, structured append). Every module carries its kind (finder,
  separator, timing, alignment, format, version, dark module, data) for
  renderers.
- `barcode::encode::linear`: EAN-13, EAN-8, UPC-A, UPC-E (also compressed
  from a UPC-A), Code 128 in the fewest symbol characters (FNC4,
  GS1-128), Code 39 (check character, Full ASCII), ITF (GS1 check digit)
  and Codabar, as widths in modules with guard bars and quiet zones.
- `barcode-encode-qr.wasm` (24,702 bytes, 11,881 gzipped) and
  `barcode-encode-1d.wasm` (19,954, 9,061), `no_std`, and their loader
  `barcode-encode.js` (`BarcodeWriter`: `qr()`, `linear()`, `KINDS`,
  `LINEAR_FORMATS`). 5 to 18 times faster than qrcode-generator 2.0.4 and
  Nayuki's generator under node; smaller versions on mixed content.
- `bench/encode.py` with `examples/encode_set.rs`: 680 symbols (every QR
  version and level, masks, Kanji and ECI; every 1D format and option)
  read back by zxing-cpp 3.2.2, all of them. `bench/encode/bench.mjs`: the
  speed and size comparison.

### Changed

- The test kit's QR encoder is now a wrapper over `barcode::encode::qr`
  (the QR rate table is unchanged at 91.0%, no wrong result).
- `barcode.wasm` and `barcode.js` are unchanged (the encoder is a feature
  the decoder build leaves off; with it compiled in, the decoder came out
  335 bytes larger). `wasm/barcode/build.sh` makes the three builds.

## [audio 0.1.0] - 2026-12-10

Audio DSP written from scratch in Rust, as a 147 KB
WebAssembly module (56 KB gzipped, 48 KB brotli) with SIMD128 and a
dependency-free JavaScript loader. Made to take LimeKit's Audio Speed and
Audio Volume tools off a 10 MB FFmpeg download, and for its Audio Studio.

### Added

- Pitch-preserving time-stretch from 0.25× to 4×, two ways: WSOLA (the
  default: one offset search for all channels, normalised correlation,
  coarse-to-fine, attack-aware when speeding up) and a phase vocoder
  (peak-locked phases with group-delay integration, onset phase reset,
  channel-coherent rotation). Exact output lengths. Three minutes of
  stereo to 1.5× in 0.1 s (WSOLA) or 0.5 s (vocoder) in Firefox.
- Pitch shift (0.25 to 4 as a ratio) by stretch plus resample, at any speed.
- Sample-rate conversion: polyphase Kaiser-windowed sinc, exact phases for
  rational ratios, "high" (120 dB) and "fast" (90 dB) presets.
- ITU-R BS.1770-4 / EBU R128 meter: momentary, short-term (every 10 ms
  internally, every 100 ms as series), integrated, loudness range
  (Tech 3342), sample peak and 4× true peak; channel weights for 5.0/5.1.
  Within ±0.1 LU of the Tech 3341 signals and 0.04 LU of FFmpeg's ebur128
  on real files.
- A look-ahead true-peak limiter (linked, click-free ramps, aligned
  output), and normalisation to a target LUFS under a true-peak ceiling as
  a static gain plus that limiter.
- Gain, fades (linear, equal-power, S-curve, exponential, logarithmic),
  and waveform peaks (exact bins, or a streaming mipmap pyramid).
- Every processor streams (push chunks, then flush), planar or
  interleaved, with a zero-copy path into and out of the module's memory.
- `audio.js`: `AudioEngine.load`, whole-signal `stretch`, `resample`,
  `loudness`, `normalize`, `limit`, `fade`, `peaks`, and streaming
  `stretcher`, `resampler`, `limiter`, `fader`, `meter`, `peakBuilder`.
- `bench/audio_compare.py`: the comparison with FFmpeg's atempo,
  rubberband, ebur128, loudnorm, swresample and soxr (test time only).

### Changed (workspace)

- `scripts/check-wasm.sh` reads an optional `wasm/<module>/rustflags`
  (the audio module's is `-C target-feature=+simd128`).
- `opt-level = 3` for the audio crates (measured 1.4 to 6 times faster
  than `"s"` for 2 KB brotli).

## [pdf 0.1.0] - 2026-12-10

PDF editing in the browser, to replace pdf-lib in LimeKit's PDF tools: a
450 KB WebAssembly module (159 KB with brotli) with a dependency-free
JavaScript loader, built on Sublime's PDF object model.

### Added

- Opening PDFs: cross-reference tables and streams through every
  incremental update, object streams, hybrid files; damaged files repaired
  by scanning (wrong offsets, truncated tables, missing headers, a catalog
  in the trailer, stray tokens); objects parsed only when used.
- Encrypted files opened with the user or owner password: RC4 40 to 128
  bits, AES-128, AES-256 (revisions 2 to 6), crypt filters.
- Page operations: copy pages between documents (shared fonts, images and
  forms copied once), reorder, duplicate, move, delete, insert blank pages,
  rotation, media and crop boxes.
- Drawing: text in the 14 standard fonts or in an embedded TrueType or
  CID-keyed OpenType font subset to the glyphs used (any Unicode, with a
  ToUnicode map), JPEG and PNG images (alpha as a soft mask), rectangles,
  ellipses, lines, SVG paths (every command), fill and stroke opacity,
  blend modes; pdf-lib's placement and rotation model.
- Metadata: the information dictionary read and written (text and dates),
  XMP read, replaced and removed.
- Saving: a full rewrite of what is reachable (removed pages, replaced
  metadata and garbage dropped), renumbered and deterministic, with object
  streams and a cross-reference stream (or a classic table), unfiltered
  streams deflated; optional AES-256 encryption with permissions.
- `pdf.js`: `PdfModule.load`, `open`, `openBlob` (streams a File into the
  module), `create`; `PdfDocument` with the operations above, `save` and
  `saveBlob`; `PdfError` codes; `permissionBits`, `pdfDate`,
  `parsePdfDate`.
- Tests: crypto vectors, a corpus of 1,679 pdf.js and qpdf test files
  fetched at test time (`scripts/pdf-corpus.sh`) checked for round trips
  and with qpdf and poppler (`bench/pdf/check.py`, a CI job); benchmarks
  against pdf-lib in node and Firefox (`bench/pdf`).
## [matte 0.1.0] - 2026-12-10

A module for background removal. A neural-network runtime written
from scratch in Rust that runs IS-Net (the network behind
`@imgly/background-removal`) from the same fp16 weights, in place of
onnxruntime-web and IMG.LY's JavaScript.

### Added

- A graph runtime for the operators matting networks use: convolutions
  (any kernel, stride, dilation) with fused ReLU, 2x2 max-pooling, bilinear
  resizing to another tensor's size, channel concatenation (read in place by
  the convolutions after it), addition and a sigmoid. NHWC tensors with
  zero borders in one arena planned by lifetime; weights kept in fp16.
- Kernels in 128-bit SIMD: Winograd F(4x4, 3x3) (and F(2x2, 3x3)) for 3x3
  stride-1 convolutions, an implicit GEMM for the rest, one 4x8
  register-blocked micro-kernel; a thread pool over shared memory.
- Two modules: `matte-threads.wasm` (174 KB, 61 KB gzipped;
  `wasm32-wasip1-threads`, for cross-origin isolated pages) and `matte.wasm`
  (125 KB, 45 KB gzipped; one thread, the fallback). `matte.js` and
  `matte-worker.js`: `Matte.load`, `loadModel` (one URL, parts, or bytes,
  with download progress), `run` (ImageData in, an alpha mask at the
  picture's size out, with progress and `AbortSignal` cancelling).
- IMG.LY's pre- and post-processing reproduced exactly, so masks match what
  LimeKit made before: within 2/255 on 24 test pictures (0.03% of bytes
  differ), the network output within 7.9e-4 of onnxruntime-web.
- 2.4 to 3 times faster than onnxruntime-web 1.21 on 1, 4 and 8 threads
  in Firefox 162 and Chrome 158, in about half the memory.
- `convert.mjs`: ONNX to the module's weights format (`"LTMATTE1"`), with no
  dependencies, deterministic, weights copied bit for bit.
- `scripts/check-wasm.sh` and `scripts/package.sh` run a module's own
  `wasm/<module>/build.sh` when it has one (several builds or targets).

## [barcode 0.2.0] - 2026-12-10

QR codes, read by the same module and the same call as the 1D formats, and
1D codes printed light on dark. The module grows from 70 KB (29 KB gzipped)
to 123 KB (53 KB gzipped).

### Added

- QR code decoding, written from scratch after ISO/IEC 18004: versions 1
  to 40, levels L, M, Q and H, all eight masks; numeric, alphanumeric,
  byte, Kanji, ECI, FNC1 (GS1) and structured append; several symbols per
  image; any rotation, perspective, blur to about 0.5 module, noise, low
  contrast, glare, damage to the correction limit, mirrored symbols and
  light-on-dark ones. Format `qr_code` (bit 8 of the formats mask).
- Reed-Solomon over GF(256) with errors and erasures: a block errors alone
  cannot correct is tried with its least confident codewords as erasures.
- `Barcode::qr` (`QrInfo`): version, level, mask, mirrored, inverted,
  structured append sequence, codewords corrected, and the character set
  of each run of bytes. `barcode.js` decodes QR text by those sets with
  `TextDecoder` (Shift JIS, ECI-named sets) and returns `qr: { version,
  ecLevel, mask, mirrored, inverted, sequence, corrected }`; QR
  `cornerPoints` are the symbol's corners.
- 1D codes printed light on dark: a line that reads nothing is read again
  with light and dark swapped.
- Test kit: a QR encoder (every version, level, mode and mask, ECI, FNC1,
  structured append), a scene renderer with perspective, glare and damage
  to the correction limit; `examples/qr_rates.rs` (the QR table, also a CI
  floor: 88% read, no wrong result), `examples/qr_debug.rs`; QR frames in
  `examples/speed.rs`; five QR fixtures; `bench/compare.py qr-synthetic`
  and `qr-samples` against zxing-cpp, quirc and qr-scanner.
- Measured: 91.0% of 600 synthetic QR images with no wrong result
  (zxing-cpp 3.2.2 87.3%, quirc 16.7%, qr-scanner 32.5%); 88.2% of
  zxing-cpp's 136 QR sample photos (zxing-cpp 91.2%, quirc 47.1%,
  qr-scanner 69.1%); a 1280x720 frame with one QR code in 12.8 ms as
  WebAssembly with every format on. `crates/barcode/README.md` has the
  tables.

### Changed

- `Format::ALL` and `FORMATS` gain `qr_code`; `Formats::ALL` is `0x1ff`.
- The size budget is 130,000 bytes.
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
