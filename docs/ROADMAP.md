# Roadmap

What limetools intends to build, in rough order. Opinionated and subject to
change; `docs/STATE.md` says what is being built right now. Every module is
written from scratch after studying the best open-source work in its area
(see `docs/CONTRIBUTING.md`), and must beat or match it on something that
matters to a browser tool: speed, size, robustness.

## Released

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
- **barcode 0.2.0**: QR decoding in the same module and call (versions 1
  to 40, all levels and modes, mirrored and inverted), and inverted 1D
  codes. Joined `barcode` rather than its own module: measured smaller
  (53 KB gzipped against 64 for two modules) and one pass per frame.

- **hash 0.1.0**: MD5, SHA-1, SHA-224/256, SHA-384/512 and CRC-32,
  streaming and several in one pass. For LimeKit's Hash Generator.
  Candidates for a 0.2 if a tool needs them: xxHash64 and BLAKE3 (BLAKE3
  is the one hash here SIMD would speed up a lot), SHA-512/256, SHA-3.

- **matte 0.1.0**: background removal; a from-scratch runtime for IS-Net
  and models made of the same operators (2.4 to 3x faster than
  onnxruntime-web, 174 KB).

## Next

0. **matte 0.2**: a WebGPU backend (WGSL, one dispatch per layer, fp16
   storage with `shader-f16`) on the same plan and weights format; fp16
   activations on the CPU path; then a small model of our own.

1. **Micro QR and rMQR** in `barcode`: one finder (Micro QR) or a finder
   and a sub-finder (rMQR), their own format information and tables; the
   QR reader's Reed-Solomon, data parsing and sampling carry over. Then
   QR Model 1 if real photos still carry it.
2. **barcode encoder** (a later `barcode` release): writing the same 1D
   formats and QR to SVG paths and RGBA, with check digits, GS1-128
   with FNC1, and quiet zones. The test kit's encoder is the start; the
   module must emit print-exact module widths.
3. **more barcode decoder work**: EAN-2/EAN-5 add-ons; Code 93; GS1 DataBar;
   Code 39 Full ASCII and its optional check character as options; ITF-14
   bearer bars; a deblurring pass for codes past σ ≈ 0.6 module of blur (the
   present limit, see the crate README); a SIMD build if the locator becomes
   the bottleneck.

- **pdf 0.2**: true redaction in content streams (text-showing operators
  and glyphs under a box removed, image pixels under it blanked), beside
  LimeKit's rasterising flatten, marked experimental until a corpus shows
  it robust; recompression (images downsampled, duplicate streams and
  fonts merged); move onto Sublime's `sublime::pdf` facade and its
  `features = ["pdf"]` build, deleting `cos::xref`, `cos::write` and the
  reading half of `crypt`. Rendering stays with pdf.js until Sublime's
  own PDF to PNG renderer exists (Sublime's, not limetools').

## Candidates

- **imagefx 0.2**: resampling (Lanczos3, Magic Kernel Sharp) so frames
  can come in at any size; an RGBA quantiser for PNG-8 with alpha
  (Image Compressor, Image to Pixel Art); lossy LZW; APNG output for Pixel
  Studio.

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
