# Roadmap

What limetools intends to build, in rough order. Opinionated and subject to
change; `docs/STATE.md` says what is being built right now. Every module is
written from scratch after studying the best open-source work in its area
(see `docs/CONTRIBUTING.md`), and must beat or match it on something that
matters to a browser tool: speed, size, robustness.

## Released

- **audio 0.3.0**: spectral edits (an STFT mask of boxes, whole or a
  span at a time) and spectrograms (streaming, any span of columns
  recomputed) for LimeKit's Audio Studio, off its TypeScript; the FFT in
  SIMD128.

- **pdf 0.3.0**: forms read, filled in with real appearances and
  flattened; fields, links and bookmarks kept when pages are copied,
  duplicated or removed. For LimeKit's Fill PDF Form and its page tools.
  Next for it: incremental saves (a filled form that keeps its signatures),
  shaping for Arabic, Hebrew and Indic text, making new fields.

- **pdf 0.2.0**: a content-stream interpreter, text with glyph positions,
  true redaction (text, image pixels with JPEGs blanked in the DCT domain,
  paths, forms, annotations; scrubbing of metadata) and compression that
  keeps pages as pages (resampling where shown, JPEG for photographs,
  lossless JPEG re-coding, deflate at maximum effort, duplicate merging).
  For LimeKit's Redact PDF, Compress PDF and PDF Studio.

- **audio 0.1.0**: time-stretch (WSOLA and a phase vocoder), pitch shift,
  resampling, EBU R128 loudness and true peak, normalisation with a
  true-peak limiter, gain, fades, waveform peaks. For LimeKit's Audio Speed
  and Audio Volume (off FFmpeg) and its coming Audio Studio. Next for it:
  formant-preserving pitch shift, a harmonic/percussive split so the
  vocoder keeps attacks sharp, and a WSOLA rule against doubled attacks
  when slowing down.

- **pdf 0.1.0**: PDF editing for LimeKit's PDF tools and PDF Studio,
  replacing pdf-lib: open (repair, object and cross-reference streams,
  RC4/AES decryption), page operations, drawing (standard 14 and embedded
  TrueType/OpenType subsets, JPEG/PNG, shapes, SVG paths, opacity and
  blend modes), Info and XMP, save with object streams and AES-256
  encryption. On Sublime's PDF object model (git dependency by tag); the
  temporary object layer moves to Sublime's `sublime::pdf` facade when it
  exists (after Sublime 1.2.0).

- **barcode 0.1.0**: 1D decoding (EAN-13, EAN-8, UPC-A, UPC-E, Code 128,
  Code 39, ITF, Codabar) from RGBA pixels. For LimeKit's Barcode Scanner in
  browsers without `BarcodeDetector` (Firefox, Safari, desktop Chrome on
  Linux and Windows).
- **imagefx 0.1.0**: palette quantisation (Oklab, variance splits +
  k-means), five dithering methods, and a streaming animated-GIF encoder
  with frame-difference optimisation and temporal stability. For LimeKit's
  Video to GIF and GIF Maker (off FFmpeg); palette-exact GIFs for Pixel
  Studio later.
- **imagefx 0.2.0**: lossless PNG and APNG writing, GIF, PNG and APNG
  reading, our own DEFLATE; Pixel Studio's import and export off UPNG.js,
  gifenc and gifuct-js. Codecs TEMPORARY(sublime).
- **barcode 0.2.0**: QR decoding in the same module and call (versions 1
  to 40, all levels and modes, mirrored and inverted), and inverted 1D
  codes. Joined `barcode` rather than its own module: measured smaller
  (53 KB gzipped against 64 for two modules) and one pass per frame.

- **hash 0.1.0**: MD5, SHA-1, SHA-224/256, SHA-384/512 and CRC-32,
  streaming and several in one pass. For LimeKit's Hash Generator.
  Candidates for a 0.2 if a tool needs them: xxHash64 and BLAKE3 (BLAKE3
  is the one hash here SIMD would speed up a lot), SHA-512/256, SHA-3.

- **table 0.1.0**: the Data Studio's engine: CSV in and out, column store,
  type reading, filter, sort, clean, summaries. **0.2.0**: join, stack,
  group, columns across. Next: formulas, number formats, a JSON reader.
  Then functions over rows, unpivot. Threads only if a budget needs them.

- **vision 0.1.0**: press on a thing, get its mask. Next: int8 weights and
  the ops of the Photo Booth's networks (a person mask, faces, landmarks).

- **matte 0.1.0**: background removal; a from-scratch runtime for IS-Net
  and models made of the same operators (2.4 to 3x faster than
  onnxruntime-web, 174 KB).

- **barcode 0.3.0**: the encoder: QR (exact segmentation, every version
  and level, module kinds for styling) and the eight 1D formats, as
  encoder-only builds (`barcode-encode-qr.wasm`, `barcode-encode-1d.wasm`)
  so generator pages never load the decoder. For LimeKit's QR Generator,
  Bulk QR and Barcode Generator (off qr-code-styling). Next for it: a
  smaller QR build (panic-free hot paths would drop Rust's formatting
  code, about 5 KB), structured-append splitting, Micro QR writing with
  Micro QR reading.

## Next

0. **matte 0.2**: a WebGPU backend (WGSL, one dispatch per layer, fp16
   storage with `shader-f16`) on the same plan and weights format; fp16
   activations on the CPU path; then a small model of our own.

1. **Micro QR and rMQR** in `barcode`: one finder (Micro QR) or a finder
   and a sub-finder (rMQR), their own format information and tables; the
   QR reader's Reed-Solomon, data parsing and sampling carry over. Then
   QR Model 1 if real photos still carry it.
2. **more barcode decoder work**: EAN-2/EAN-5 add-ons; Code 93; GS1 DataBar;
   Code 39 Full ASCII and its optional check character as options; ITF-14
   bearer bars; a deblurring pass for codes past σ ≈ 0.6 module of blur (the
   present limit, see the crate README); a SIMD build if the locator becomes
   the bottleneck.

- **pdf 0.4**: CCITT fax and JBIG2 decoders so scanned pages under a
  redaction box are blanked instead of flattened; Type1 to CFF conversion
  and subsetting of embedded fonts in compression (where Ghostscript
  still wins on text-heavy files), JPEG re-quantisation in the DCT domain;
  then the move onto Sublime's `sublime::pdf` facade and its `features =
  ["pdf"]` build, deleting `cos::xref`, `cos::write` and the reading half
  of `crypt`. Rendering stays with pdf.js until Sublime's own PDF to PNG
  renderer exists (Sublime's, not limetools').

## Candidates

- **imagefx 0.4**: resampling (Lanczos3, Magic Kernel Sharp) so frames
  can come in at any size; an RGBA quantiser for PNG-8 with alpha
  (Image Compressor, Image to Pixel Art). Then the move onto
  Sublime's GIF and APNG codecs (its `images` feature) when they exist:
  the TEMPORARY(sublime) codecs behind `imagefx::codec` go, the editor
  side and the JavaScript API stay.

- **pixel**: pixel-art upscalers for LimeKit's Pixel Studio: xBRZ (2x-6x),
  hqx (hq2x/3x/4x), scale2x/scale3x (EPX), each exact to its reference on a
  test corpus, plus nearest and integer scaling with palette preservation.
- **rotsprite**: RotSprite rotation (scale-up with scale2x-style rules,
  rotate, scale down) for Pixel Studio, with clean single-pixel lines at any
  angle.
- **filters**: fast image filters for the image tools: Gaussian and box
  blur (separable, O(1) per pixel), pixelate, ordered and error-diffusion
  dithering (Floyd-Steinberg, Atkinson, Bayer) to arbitrary palettes, with
  SIMD.
- **diff**: text diff (Myers with linear space, patience and histogram
  variants, word and character granularity) for a diff tool that handles
  megabyte inputs without freezing the page.
- **ocr** (later): a small text recogniser for printed text, the largest
  and most uncertain of these.

## Not planned

- Wrapping existing libraries (rxing, zxing-cpp, OpenCV) as modules. The
  only exception the owner allows is something impossible to match, such as
  FFmpeg, and none is planned.
