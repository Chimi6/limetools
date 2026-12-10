# barcode in the browser

`barcode.wasm` reads one-dimensional barcodes from pixels inside the
visitor's browser: EAN-13, EAN-8, UPC-A, UPC-E, Code 128 (and GS1-128),
Code 39, ITF (Interleaved 2 of 5, ITF-14 included) and Codabar, at any
angle, upside down, several to an image. Pictures never leave the machine.
The module has no dependencies and no JavaScript beyond `barcode.js`, the
one small file that moves pixels in and results out. It is 70 KB (29 KB
gzipped) and reads a 1280x720 camera frame in 3 to 7 ms.

It is meant for the browsers where the Shape Detection API's
`BarcodeDetector` is missing (Firefox, Safari, desktop Chrome on Linux and
Windows), and its results have the `DetectedBarcode` shape, so a page can
use whichever is there.

## Use it on a page

Put `barcode.wasm` and `barcode.js` next to your page and:

```html
<script type="module">
  import { BarcodeReader } from "./barcode.js";
  const reader = await BarcodeReader.load(new URL("./barcode.wasm", import.meta.url));

  // A still image: draw it to a canvas, then
  const found = reader.decode(ctx.getImageData(0, 0, canvas.width, canvas.height), { tryHarder: true });
  for (const code of found) console.log(code.format, code.text);
</script>
```

For a camera, decode each frame with the default options (fast) and let the
next frame catch what this one missed:

```js
const video = document.querySelector("video"); // playing a getUserMedia stream
function tick() {
  ctx.drawImage(video, 0, 0, canvas.width, canvas.height);
  const found = reader.decode(ctx.getImageData(0, 0, canvas.width, canvas.height));
  if (found.length) onCodes(found);
  requestAnimationFrame(tick);
}
```

`index.html` in this folder is a complete page (a file picker and the
camera, with the codes outlined). It must be served over HTTP(S): browsers
refuse to fetch a module from `file://`. Any static host works.

Falling back from the native detector:

```js
const native = "BarcodeDetector" in globalThis &&
  (await BarcodeDetector.getSupportedFormats()).includes("ean_13");
const detect = native
  ? (bitmap) => new BarcodeDetector().detect(bitmap)
  : async (imageData) => reader.decode(imageData);
```

## API (`barcode.js`)

- **`BarcodeReader.load(source)`**: `source` is a URL, a `Response`, an
  `ArrayBuffer` or a `Uint8Array` of `barcode.wasm`. Resolves to a reader.
  One reader per page (or per worker) is enough; it keeps its buffers from
  call to call.
- **`reader.decode(imageData, options?)`** or
  **`reader.decode(pixels, width, height, options?)`**: `pixels` is a
  `Uint8Array` or `Uint8ClampedArray` of RGBA, `width * height * 4` bytes
  (an `ImageData`'s `data`). Returns an array of results, most certain
  first, empty when there is no code. Throws a `RangeError` for a buffer of
  the wrong size or an unknown format name.
- **Options**:
  - `formats`: names from `FORMATS` to report (all by default). Fewer is a
    little faster and can only lower the chance of a misread.
  - `tryHarder`: for still images. More candidate regions, lines at eight
    angles over the whole image when the regions read nothing, and slightly
    turned lines for a region that read nothing: about five times the time
    (25 ms a 1280x720 frame) for the hard cases. Leave it off for live
    frames.
  - `gray`: the pixels are one byte each (luma), `width * height` bytes.
- **A result**:

  ```js
  {
    format: "ean_13",          // ean_13 ean_8 upc_a upc_e code_128 code_39 itf codabar
    text: "5901234123457",     // see below
    rawValue: "5901234123457", // the same, as BarcodeDetector names it
    bytes: Uint8Array,         // the decoded bytes (differ from text only for Code 128 above 127)
    gs1: false,                // Code 128 that began with FNC1 (GS1-128)
    cornerPoints: [{x, y}, {x, y}, {x, y}, {x, y}], // also as `corners`
    boundingBox: { x, y, width, height },
    lines: 12,                 // scan lines that read it: more, more certain
  }
  ```

  `text`: EAN and UPC with their check digit; a 13-digit EAN beginning with
  0 is reported as `upc_a` with 12 digits; UPC-E as its 8 digits (number
  system, six digits, check). Code 128 with a GS1 FNC1 after the first
  position as ASCII GS (`\u001d`), and bytes above 127 (FNC4) as Latin-1.
  Code 39 without its `*` frame (Full ASCII and the optional check
  character are not applied). Codabar without its A/B/C/D start and stop.
  ITF as its digits.

  `cornerPoints` run in reading order: the start and end of the first scan
  line that read the code, then the end and start of the last. They span
  the bars, guard bars included, and the height the lines covered (not the
  quiet zones and not the printed digits).
- **`reader.frame(width, height, options?)`** and
  **`reader.decodeFrame(width, height, options?)`**: the zero-allocation
  path. `frame` returns a `Uint8ClampedArray` view of the module's own pixel
  buffer; write a frame into it (from a WebGL `readPixels`, or `.set()`)
  and call `decodeFrame`. The view is valid until the next call into the
  module. `decode` is `frame(...).set(pixels)` then `decodeFrame`: one copy
  of the pixels into the module's memory, which is unavoidable from an
  `ImageData` (WebAssembly reads only its own memory); the buffer is reused,
  so nothing is allocated per frame.
- **`reader.version`**: the module's version.
- **`FORMATS`**: the format names, in the order of the module's bit mask.

A call that traps (the module ran out of memory) throws; the reader makes a
fresh instance from the compiled module first, so the next call works.

## Size and speed

`barcode.wasm` 0.1.0: 70,193 bytes, 29,392 gzipped. `scripts/check-wasm.sh`
holds it to `size-budget` (74,000) in CI. Built with `opt-level = "s"`,
chosen by measuring the four levels on the same code (node 22, V8, mean of
20 frames each, 1280x720 photo-like frames from the `speed` example, best of
three runs per frame, on a machine with other work running):

| opt-level | bytes | gzipped | one code, ms | no code, ms | four codes, ms | try_harder, one code, ms |
|---|--:|--:|--:|--:|--:|--:|
| `"z"` | 68,418 | 28,579 | 3.87 | 7.03 | 7.48 | 29.6 |
| `"s"` | 70,193 | 29,392 | 3.58 | 5.95 | 6.79 | 25.9 |
| `2` | 76,115 | 31,437 | 3.28 | 5.81 | 6.03 | 25.8 |
| `3` | 80,070 | 32,550 | 3.40 | 5.86 | 6.23 | 32.6 |

`"s"` is within a few percent of `2` and `3` for 8 to 12 percent fewer
bytes, and 15 percent faster than `"z"` for 1.8 KB. The target was 30 ms a
1280x720 frame; the default path takes a fifth of that. There is no SIMD
build: the time is spread over the locator, line sampling and decoding,
none of which dominates enough to pay for a second module.

What the bytes are: Rust's allocator (dlmalloc) about 7 KB, the standard
library's panic formatting about 5 KB, the symbol tables 1 KB, and the rest
the locator, scanner and decoders. `f32::clamp` was replaced by a
two-line helper because its panic message formats floats, which pulled in
20 KB of float printing.

## Build it

```
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown -p limetools-barcode-wasm
node wasm/barcode/smoke.mjs
```

The module lands at
`target/wasm32-unknown-unknown/release/limetools_barcode_wasm.wasm`;
`scripts/check-wasm.sh` builds it the way releases do (panic paths mapped
away from the checkout), runs the smoke test, and checks the size budget.
`node wasm/barcode/bench.mjs DIR` times it on frames written by
`cargo run --release -p limetools-barcode --features testkit --example speed -- --write DIR`.

## How it works

`src/lib.rs` exports six C-ABI functions over the module's linear memory:
`frame(len)` (the pixel buffer, grown as needed and kept), `decode(width,
height, formats, flags)`, `result_ptr`/`result_len` (the results as JSON,
written by hand: the standard formatting code would be a third of the
module), and `version_ptr`/`version_len`. There is no `unsafe` in it: the
host reads and writes memory through the pointers these return. The
decoder is `crates/barcode`; its README explains the method and its decode
rates.
