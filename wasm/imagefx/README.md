# imagefx in the browser

`imagefx.wasm` makes and reads animated GIFs, APNGs and PNGs inside the
visitor's browser: a perceptual (Oklab) palette quantiser, five dithering
methods, a streaming GIF encoder that writes only what changes from frame
to frame, a lossless PNG and APNG encoder, and GIF, PNG and APNG decoders
that composite frames as browsers do. Pictures never leave the machine.
The module has no dependencies and no JavaScript beyond `imagefx.js`, the
one small file that moves pixels in and bytes out. It is 174 KB (68 KB
gzipped), turns a 5-second, 15 fps, 480x270 clip into a GIF in about
0.5 s, and writes pixel-art APNGs 2.5 times faster and smaller than
UPNG.js.

The GIF, PNG and APNG codecs are TEMPORARY(sublime): Sublime, the
owner's converter, will own the file formats, and this module will use
its codecs behind the same JavaScript API (`crates/imagefx/README.md`,
"Who owns what").

## Use it on a page

Put `imagefx.wasm` and `imagefx.js` next to your page and:

```html
<script type="module">
  import { ImageFx } from "./imagefx.js";
  const fx = await ImageFx.load(new URL("./imagefx.wasm", import.meta.url));

  // frames: ImageData (or RGBA Uint8Array / Uint8ClampedArray), all one size
  const gif = fx.createGif(width, height, { dither: "floyd-steinberg", quality: 90 });
  for (const f of frames) gif.observe(f);          // one palette from every frame
  const parts = [];
  for (const f of frames) {
    gif.addFrame(f, { delay: 67 });                // milliseconds
    parts.push(gif.take());                        // stream the bytes out as they come
  }
  parts.push(gif.finish());
  const blob = new Blob(parts, { type: "image/gif" });
</script>
```

Run it in a Web Worker for anything bigger than a few frames; the module
works the same there. `index.html` in this folder is a complete page (a
video or images in, a GIF out). It must be served over HTTP(S).

## API (`imagefx.js`)

- **`ImageFx.load(source)`**: `source` is a URL, a `Response`, an
  `ArrayBuffer` or a `Uint8Array` of `imagefx.wasm`. One instance per page
  or worker is enough.
- **`fx.version`**: e.g. `"0.1.0"`.
- **`fx.createGif(width, height, options?)`** returns a writer for RGBA
  frames. Options:
  - `colors`: 2 to 256 (256). One is kept back for transparency.
  - `speed`: 1 (best palette) to 10 (fastest), 4.
  - `quality`: 1 to 100 (90). Below 100 a pixel keeps the colour already on
    screen when that is nearly as good as a new choice: smaller files and a
    dither that does not shimmer. 100 keeps only what is no worse.
  - `dither`: `"floyd-steinberg"` (default), `"atkinson"`, `"bayer"`,
    `"blue-noise"` or `"none"` (`DITHER` lists them).
  - `ditherStrength`: 0 to 1 (1).
  - `palette`: `"global"` (one palette from every frame given to `observe`,
    or from the first frame if none were) or `"per-frame"` (a local palette
    per frame, of the pixels it changes, for clips whose colours change
    completely).
  - `repeat`: `0` loop forever (default), `-1` play once, `n` repeat n more
    times.
  - `optimize`: `false` writes every frame whole (default on).
  - `lossy`: 0 (default) to 200. Near colours are written where that
    compresses better, each at most 0.3 x `lossy` levels off: 30 is hard
    to see, 60 often halves the file, above 100 shows. Needs `optimize`.
- **`fx.createIndexedGif(width, height, options?)`** returns a writer for
  frames that are already palette indices (pixel art): nothing is
  quantised or dithered and colours are written exactly. Options:
  `palette` (the global palette as RGB or RGBA bytes, `paletteFormat:
  "rgba"` for the latter, or an array of `[r, g, b]`; leave it out to give
  each frame its own), `transparentIndex` (the index that means
  transparent), `repeat`, `optimize`, `lossy`.
- **A writer**:
  - `observe(frame)`: adds an RGBA frame's colours to the global palette;
    call it for every frame (or a sample) before the first `addFrame`.
  - `addFrame(frame, { delay })`: encodes a frame shown for `delay`
    milliseconds (100 by default). Delays are rounded to the GIF's
    centiseconds without drift and never below 2 (browsers play shorter
    delays as 10). For an indexed writer, `frame` holds one index a pixel,
    and `palette` and `transparentIndex` options give that frame its own
    palette. A frame that changes nothing extends the previous one.
  - `frame()`: the module's own input buffer (a `Uint8ClampedArray` view)
    to write the next frame into, then `observe()` or `addFrame()` with no
    pixels: no copy at all (`VideoFrame.copyTo`, WebGL `readPixels`).
    Valid until the next call into the module.
  - `take()`: the bytes written since the last `take` (a copy). The last
    frame is held back until the next `addFrame` or `finish`.
  - `finish()`: ends the GIF, returns the remaining bytes and frees the
    writer. `free()` drops a writer without finishing.
- **`fx.quantize(imageData, options?)`** or `fx.quantize(pixels, width,
  height, options?)`: one image to `colors` colours (options `colors`,
  `speed`, `dither`, `ditherStrength`). Returns `{ palette, indices,
  transparentIndex, exact, width, height }`: `palette` is RGBA bytes (the
  transparent entry, if any, last with alpha 0), `indices` one byte a
  pixel, `exact` true when no colour was lost (an image with few colours
  gets exactly its colours).
- **`fx.remap(imageData, palette, options?)`** or `fx.remap(pixels, width,
  height, palette, options?)`: one image to a given palette (RGB bytes, RGBA
  bytes with `paletteFormat: "rgba"`, or `[r, g, b]` arrays). `dither`
  defaults to `"none"`, so colours already in the palette map exactly.
- Errors: `RangeError` for a wrong buffer size, an unknown dither or an
  out-of-range option. A crash inside the module (out of memory) reloads
  it; that call throws, and open writers stop working.

- **`fx.encodePng(imageData, options?)`** or `fx.encodePng(pixels, width,
  height, options?)`: a lossless PNG (every pixel decodes to the exact
  RGBA given). Options: `effort` (0 stored, 1 to 9, 6 by default; 9 is
  10 to 30% smaller and ten times slower), `palette` (RGBA bytes or `[r,
  g, b, a]` arrays: colours to put first, in this order, when the image
  fits a palette), `paletteMode: "exact"` (write exactly that palette),
  `truecolor` (never a palette).
- **`fx.createApng(width, height, options?)`** returns a writer: options
  of `encodePng`, `repeat` (0 loop forever, -1 play once, n repeat n more
  times, as for GIF), `optimize` (false writes every frame whole),
  `indexed: true` (frames are palette indices into `palette`).
  `addFrame(frame, { delay })` (ms), `finish()` returns the file (one
  frame: a plain PNG), `free()`. Frames are held until `finish`.
- **`fx.decode(bytes, options?)`**: a GIF, PNG or APNG to `{ format,
  width, height, repeat, comments, frames }`; each frame `{ rgba, delay,
  x, y, width, height, dispose, blend, transparentIndex }`, where `rgba`
  is the whole picture as a browser shows it while that frame is up and
  `delay` is in ms as written (0 stays 0; browsers play GIF delays under
  20 ms as 100). Options: `maxPixels` (2^28), `maxFrames`, `raw: true`
  (GIF: the file's own frames, `indices` of the frame's rectangle and its
  `palette` as RGB bytes, for importing with the file's palette).
  Throws a `RangeError` for something that is not a GIF or PNG.
- **`fx.openImage(bytes, options?)`**: the same, frame by frame
  (`next()`, `nextRaw()`, `rewind()`, `free()`, and `format`, `width`,
  `height`, `frameCount`, `repeat`, `comments`), for big files.

### Pixel art (Pixel Studio)

```js
const gif = fx.createIndexedGif(w, h, { palette: [[0, 0, 0], [255, 0, 80], ...], transparentIndex: 0 });
for (const f of frames) gif.addFrame(f.indices, { delay: f.ms });
const bytes = gif.finish();
```

Colours are written exactly, frames that do not change merge into the
previous delay, and pixels that turn transparent are cleared with the
right disposal. APNG and PNG keep translucent pixels too:

```js
const apng = fx.createApng(w, h, { effort: 9, palette: projectPaletteRgba });
for (const f of frames) apng.addFrame(f.rgba, { delay: f.ms });
const png = apng.finish();
const back = fx.decode(png);            // back.frames[i].rgba === frames[i].rgba, byte for byte
```

## Size and speed

`imagefx.wasm` 0.3.0: 173,763 bytes, 67,530 gzipped; `size-budget` holds
it to 175,000 in CI (0.1.0 was 78,378: DEFLATE both ways, the PNG and APNG
writer and the three readers are the difference). It replaces, for Pixel
Studio, UPNG.js with pako, gifenc and gifuct-js. `opt-level = "s"` like the workspace: `3` was 2 percent
faster at 2 KB more, and a `+simd128` build no faster at all, since the
time goes to table reads and the serial error diffusion
(`crates/imagefx/README.md` has the numbers). The standard library's
sorts were replaced by one radix sort (each generic sort was 5 to 10 KB).

## Build it

```
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown -p limetools-imagefx-wasm
node wasm/imagefx/smoke.mjs
```

The smoke test writes GIFs with every dither in both palette modes,
decodes them back (`gifdecode.mjs`, a small test-only decoder that
composites frames as browsers do) and checks frame counts, delays, sizes
and pixels, the indexed path with transparency and disposal, single-image
quantise and remap; writes APNGs at three efforts, PNGs (palette order,
indexed, true colour) and decodes them with the module's own decoder,
byte for byte; decodes a GIF composited and raw and checks it against
`gifdecode.mjs`, and truncations; errors, and the time of a 75-frame
480x270 clip.

## How it works

`src/lib.rs` exports C-ABI functions over the module's linear memory: an
input buffer (`input(len)`) the host writes pixels into, an output buffer
(`output_ptr`, `output_len`), `quantize`, `remap`, and handle-based GIF
writers (`anim_new`, `anim_observe`, `anim_push` for RGBA; `gif_new`,
`gif_push` for indexed frames; `gif_take`, `gif_finish`, `gif_free`),
PNG writers (`png_new`, `png_push`, then `gif_finish`), and decoders
(`decode_open`, `decode_info`, `decode_next` with `decode_canvas`,
`decode_raw`, `decode_rewind`). The file formats come in through
`imagefx::codec` only, the seam where Sublime's codecs will replace ours.
There is no `unsafe` in it. The method is in `crates/imagefx/README.md`.
