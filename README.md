# limetools

Small, fast, from-scratch Rust → WebAssembly engines for
[LimeKit](https://github.com/Chimi6)'s browser tools.

LimeKit is a tools site that runs entirely in the visitor's browser: files
and camera frames never leave the machine. limetools holds the heavy parts
of its tools as independent WebAssembly modules. Each module is built,
versioned and released on its own, so a page downloads only the module it
uses, and each comes with a dependency-free JavaScript loader (no
wasm-bindgen, no bundler).

Every module is our own implementation, written after studying the best
open-source projects in its area and credited in its README, with the aim
of being a little better than them where a browser tool feels it: faster,
smaller, more robust. Nothing is wrapped or vendored.

## Modules

| module | what it does | size (gzipped) | latest |
|---|---|--:|---|
| [`imagefx`](crates/imagefx/README.md) | Palette quantisation (Oklab), five dithering methods and a streaming animated-GIF encoder, lossless or lossy, that writes only what changes (a 5 s 480x270 clip in about 0.5 s, up to 26% smaller than FFmpeg's palettegen/paletteuse at higher quality); lossless PNG and APNG writing (smaller and 2.5x faster than UPNG.js on sprites) and GIF, PNG and APNG reading as browsers composite them | 68 KB | 0.3.0 |
| [`matte`](crates/matte/README.md) | Background removal: runs IS-Net (fp16 weights converted from ONNX) on its own runtime, with SIMD and threads; an alpha mask at the picture's size, 2.4 to 3x faster than onnxruntime-web | 61 KB (threads), 45 KB | 0.1.0 |
| [`vision`](crates/vision/README.md) | Finds things in pictures with small networks (converted from TensorFlow Lite and ONNX) on matte's kernels: the thing under a press in 0.11 s, the people in a frame of video in 4 ms, faces near and far in 19 ms, 478 points on a face in 10 ms, the printed text on a page (Latin letters) with the place of every word in 1.5 s; one thread | 73 KB | 0.3.0 |
| [`pdf`](crates/pdf/README.md) | Edits PDFs: open (repaired, encrypted), merge, split, reorder, rotate, draw text (standard or embedded Unicode fonts), images and shapes, metadata, save with object streams, AES-256 encryption; 40 to 60 times faster than pdf-lib on large files. Page text with positions, true redaction (text and pixels under a box leave the file, the rest stays text), compression without rasterising. Forms filled in, drawn as every viewer shows them, flattened, and kept through merging and splitting, as are bookmarks. Two builds: the core (214 KB) for page tools, the full one for text, redaction, compression and forms | 379 KB | 0.3.0 |
| [`barcode`](crates/barcode/README.md) | Reads QR codes (versions 1 to 40, all levels, Kanji/ECI, mirrored, light-on-dark) and EAN-13, EAN-8, UPC-A, UPC-E, Code 128, Code 39, ITF and Codabar from RGBA pixels in one call: any angle, blur, perspective, poor light, several per image; a 1280x720 camera frame in 10 to 14 ms. Writes them too, in encoder-only builds: QR with exact segmentation and module kinds for styling, 5 to 18 times faster than qrcode-generator; the 1D formats as module widths | 53 KB; writers 12 KB (QR), 9 KB (1D) | 0.3.0 |
| [`hash`](crates/hash/README.md) | MD5, SHA-1, SHA-224/256, SHA-384/512 and CRC-32, streaming, several algorithms over one pass; 2 to 9 times LimeKit's former TypeScript hashers (MD5 842, SHA-256 358, SHA-512 516 MB/s in Firefox) | 11 KB | 0.1.0 |
| [`table`](crates/table/README.md) | Opens CSV files of millions of rows, finds what every column is without changing a character, and filters, sorts by language, cleans, joins, sums exactly and writes them; a million rows (118 MB) read in about 0.6 s and held in 100 MB | 151 KB | 0.2.0 |
| [`audio`](crates/audio/README.md) | Time-stretch (0.25× to 4×, pitch kept) and pitch shift, resampling, EBU R128 loudness and true peak, normalisation under a true-peak limiter, gain, fades, waveform peaks, silence detection, spectral-gate noise reduction, spectral edits and spectrograms; three minutes of stereo to 1.5× in 0.1 s | 76 KB | 0.3.0 |

Next on the list (`docs/ROADMAP.md`): Micro QR, pixel-art upscalers (xBRZ, hqx, scale2x) and RotSprite rotation,
fast image filters, text diff, and later OCR.

## Using a module

Download a release (`<module>-<version>-wasm.zip`, from the GitHub Releases
page; tags are `<module>-v<version>`), check it against the release's
`SHA256SUMS`, and serve the `.wasm` and `.js` with the page:

```js
import { BarcodeReader } from "./barcode.js";
const reader = await BarcodeReader.load(new URL("./barcode.wasm", import.meta.url));
const codes = reader.decode(ctx.getImageData(0, 0, width, height));
```

Each module's `wasm/<module>/README.md` (also in its zip) has the API.

## Layout

```
crates/<module>/   the pure Rust core: no_std (with alloc) where practical,
                   no dependencies, tested natively
wasm/<module>/     the wasm32 export layer, the JavaScript loader, a node
                   smoke test, a demo page, and the module's size budget
scripts/           check-wasm.sh (build, smoke, size budget), package.sh
                   (release zip), check-versions.sh, changelog-section.sh
bench/compare.py   test-time barcode and QR comparison with zxing-cpp, quirc
                   and qr-scanner (with its drivers; never shipped)
bench/encode.py, bench/encode/  test-time encoder checks with zxing-cpp and
                   the comparison with qrcode-generator and Nayuki's
                   generator (never shipped)
bench/gif/         test-time GIF encoder comparison (FFmpeg, ImageMagick,
                   gifenc, gifski, gifsicle when installed; never shipped)
bench/anim/        test-time PNG/APNG/GIF comparison with UPNG.js, gifenc,
                   gifuct-js, and cross-checks with Pillow (never shipped)
bench/pdf/         test-time comparison with pdf-lib and the corpus check
                   with qpdf, poppler and pypdf (never shipped)
bench/audio_compare.py  test-time comparison with FFmpeg for audio (never shipped)
docs/              STATE.md (now), ROADMAP.md (next), RELEASING.md,
                   CONTRIBUTING.md
```

## Building

```
rustup target add wasm32-unknown-unknown wasm32-wasip1-threads
cargo test --workspace
./scripts/check-wasm.sh          # builds every module, smoke-tests it under node, checks its size
```

CI (`.github/workflows/ci.yml`) runs formatting, clippy, documentation,
the tests on Linux, macOS and Windows, a decode-rate floor, and the
WebAssembly build with its smoke test and size budget on every push.
`docs/RELEASING.md` has the release process.

## License

GNU Affero General Public License, version 3 or later, like Sublime.
`LICENSING.md` says what that means in practice; `NOTICE` has the credits
that are not code.
