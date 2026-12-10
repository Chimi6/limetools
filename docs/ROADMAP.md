# Roadmap

What limetools intends to build, in rough order. Opinionated and subject to
change; `docs/STATE.md` says what is being built right now. Every module is
written from scratch after studying the best open-source work in its area
(see `docs/CONTRIBUTING.md`), and must beat or match it on something that
matters to a browser tool: speed, size, robustness.

## Released

- **barcode 0.1.0**: 1D decoding (EAN-13, EAN-8, UPC-A, UPC-E, Code 128,
  Code 39, ITF, Codabar) from RGBA pixels. For LimeKit's Barcode Scanner in
  browsers without `BarcodeDetector` (Firefox, Safari, desktop Chrome on
  Linux and Windows).
- **imagefx 0.1.0**: palette quantisation (Oklab, variance splits +
  k-means), five dithering methods, and a streaming animated-GIF encoder
  with frame-difference optimisation and temporal stability. For LimeKit's
  Video to GIF and GIF Maker (off FFmpeg); palette-exact GIFs for Pixel
  Studio later.

- **hash 0.1.0**: MD5, SHA-1, SHA-224/256, SHA-384/512 and CRC-32,
  streaming and several in one pass. For LimeKit's Hash Generator.
  Candidates for a 0.2 if a tool needs them: xxHash64 and BLAKE3 (BLAKE3
  is the one hash here SIMD would speed up a lot), SHA-512/256, SHA-3.

## Next

1. **qr**: QR code decoding (finder patterns, perspective sampling,
   Reed-Solomon over GF(256), all versions and masks, numeric, alphanumeric,
   byte, Kanji and ECI modes). LimeKit has a working JavaScript fallback, so
   the bar is to be smaller and faster than it with a better read rate on
   blurred and tilted phone photos; then Micro QR. It may join `barcode` as
   a second entry point or stay its own module; decided by size.
2. **barcode encoder** (a `barcode` 0.2): writing the same 1D formats (and
   QR once `qr` exists) to SVG paths and RGBA, with check digits, GS1-128
   with FNC1, and quiet zones. The test kit's encoder is the start; the
   module must emit print-exact module widths.
3. **barcode 0.2 decoder work**: EAN-2/EAN-5 add-ons; Code 93; GS1 DataBar;
   Code 39 Full ASCII and its optional check character as options; ITF-14
   bearer bars; a deblurring pass for codes past σ ≈ 0.6 module of blur (the
   present limit, see the crate README); a SIMD build if the locator becomes
   the bottleneck.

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
