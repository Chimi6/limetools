# matte in the browser

`matte` removes the background of a picture inside the visitor's browser:
an alpha mask at the picture's own size, from a neural network (IS-Net,
the model `@imgly/background-removal` runs) on our own runtime, written
from scratch in Rust: SIMD, threads, no dependencies. Pictures never leave
the machine. It runs the same fp16 weights as onnxruntime-web and gives the
same masks (at most 2/255 apart on 24 test pictures, 0.03% of pixels
differing at all), 2.4 to 3 times faster, with 174 KB of WebAssembly
instead of onnxruntime-web's 11.8 MB, in about half the memory.

The model is not in the module or its release: it is 88 MB. `convert.mjs`
(in the release) turns an ONNX file into the module's format, at build
time or in a page; see "Models" below.

## Use it on a page

Serve `matte-threads.wasm`, `matte.wasm`, `matte.js` and
`matte-worker.js` from one folder of the page's origin, and the model
file (or its parts) anywhere on the same origin:

```html
<script type="module">
  import { Matte } from "./matte.js";
  const matte = await Matte.load(new URL("./matte-threads.wasm", import.meta.url));
  await matte.loadModel("/models/isnet.matte", {
    onProgress: ({ done, total }) => console.log(`model ${Math.round((100 * done) / total)}%`),
  });

  // An ImageData (from a canvas), or { data, width, height } with RGBA bytes.
  const { mask } = await matte.run(ctx.getImageData(0, 0, width, height), {
    onProgress: ({ done, total }) => console.log(`${Math.round((100 * done) / total)}%`),
  });
  // mask: Uint8Array, one alpha byte per pixel, width * height.
  const image = ctx.getImageData(0, 0, width, height);
  for (let i = 0; i < mask.length; i++) image.data[4 * i + 3] = mask[i];
  ctx.putImageData(image, 0, 0);
</script>
```

`index.html` in this folder is a complete page (load a model, pick a
picture, see the cut-out, cancel). Pages must be served over HTTP(S).

## API (`matte.js`)

- **`Matte.load(source, options)`** starts the workers and resolves to a
  `Matte`. `source` is the URL (or a `Response`, or the bytes) of
  `matte-threads.wasm` or `matte.wasm`. Options:
  - `threads`: how many threads to compute on. Default: the machine's
    cores (`navigator.hardwareConcurrency`), at most 8. `1` loads the
    one-thread module.
  - `fallback`: where `matte.wasm` is, when it is not beside `source`
    (needed when `source` is bytes).
  - `worker`: the URL of `matte-worker.js`, when it is not beside
    `matte.js` (same origin).
  - `maximumMemory`: the most bytes the shared memory may grow to (2 GiB by
    default; where the engine refuses, the loader halves it until it is
    granted). IS-Net at 1024 x 1024 uses about 390 MB.
  - `model`, `onProgress`: a model to load straight away (as `loadModel`).
- **`matte.loadModel(source, { onProgress })`**: `source` is a URL, a list of
  URLs whose contents are joined in order (a file split into parts, for
  hosts with a file-size limit), or the bytes. Downloads happen in the
  worker; `onProgress({ phase: "download", done, total })` counts bytes
  (`total` is 0 when the server sends no `Content-Length`). Resolves to
  `{ parameters, threads, bytes }`; rejects with the reason when the file is
  not a model the runtime reads.
- **`matte.run(image, options)`** resolves to `{ mask, width, height, ms,
  arenaBytes, memoryBytes }`. Options:
  - `onProgress({ phase: "run", done, total })`: the network's work done,
    in multiply-accumulates, between layers (about every 30 ms).
  - `signal`: an `AbortSignal`. Aborting rejects the run with an
    `AbortError`. With threads the run stops at the next layer and the
    module carries on; with one thread the worker is ended and the next
    call starts a new one (reloading the model from the same source).
  - `size`: the square size the network runs at (default: the size it was
    trained at, 1024 for IS-Net). Smaller is faster and coarser; it must
    survive the network's five halvings (at least 64 for IS-Net).
  - `raw`: also return `raw`, the network's own output (`size` x `size`
    floats, 0 to 1), for tests.
- **`matte.close()`** ends the workers. Properties: `threaded`, `threads`,
  `module` (`"matte-threads.wasm"` or `"matte.wasm"`), `version`.
- **`Matte.supported()`**: `{ threads, wasm }` without loading anything.

Calls are queued in order. A call that fails inside the module (it should
not; the model and sizes are checked first) rejects, and the workers are
replaced on the next call.

## Threads, and what the page must send

Threads share one memory, which a browser gives a page only when it is
cross-origin isolated. The page and `matte-worker.js` must be served with

```
Cross-Origin-Opener-Policy: same-origin
Cross-Origin-Embedder-Policy: require-corp
```

(`credentialless` also works in Chrome and Firefox). If the page has a
Content-Security-Policy, `worker-src` must allow the folder and
`script-src` must allow `'wasm-unsafe-eval'`. No `'unsafe-eval'` is needed.
Where the page is not isolated, `load` falls back to `matte.wasm` (one
thread, the same API and the same results) and does not download the
threaded module.

`load` starts `threads + 1` workers up front: one runs the calls (a run
waits for its threads, which a page's main thread may not), and `threads`
are the pool (`threads - 1` threads compute beside the first; one is
spare). They sleep between runs. The threaded module is built for
`wasm32-wasip1-threads`: its standard library asks the host for a thread
through `wasi` `thread-spawn`, which `matte-worker.js` answers by waking a
pool worker with `Atomics.notify` on a shared control block; the other
imports are six WASI functions answered in the worker without reaching a
file, the network or the page (the environment is empty, the clock is
`performance.now`, standard error is kept for a crash message). The
compute worker's instance is made first: the first instance on a memory
initialises it and is the module's main thread.

## Models

A model file holds a graph of the operators the runtime has (convolution
with ReLU, 2x2 max-pooling, bilinear resizing to another tensor's size,
channel concatenation, addition, sigmoid) and its fp16 weights. IS-Net
is made of nothing else. `convert.mjs` writes one from an ONNX file, under
node or in a page, with no dependencies:

```
node convert.mjs isnet_fp16.onnx isnet.matte
```

```js
import { convertOnnx } from "./convert.mjs";
const { bytes, info } = convertOnnx(onnxBytes); // info: { trainSize, ops, convs, parameters, bytes }
```

It reads ONNX's fp16 or fp32 initialisers (fp32 is rounded to fp16), folds
the shape glue (`Shape`, `Slice`, constant `Concat`, `Cast`) away, fuses
each ReLU into its convolution, and refuses, naming the node, anything the
runtime cannot run. The fp16 values are copied bit for bit: a converted
IS-Net holds exactly the weights of the ONNX file. The same input always
gives the same bytes, so a build can pin the output's SHA-256.

For IS-Net, IMG.LY's `isnet_fp16` from `@imgly/background-removal-data`
1.7.0 (reassembled from its chunks) converts to an 88,026,114-byte file,
SHA-256 `789aac43e19f4ea5a0642d4ca0e128ba8182b02cb0355937e2c714ce7c88f2c4`.
That package is AGPL-3.0: a converted copy is a modified version of it, so
serve its `LICENSE.md` beside the file and say that it was converted (the
weights unchanged) and from what.

### The weights format

Little-endian. `"LTMATTE1"`, a `u32` count of the header words, then the
header: format version (1), train size, tensor count, op count, input
tensor (0), output tensor, the input normalisation (`f32` mean and
standard deviation per RGB channel, on 0..255 values), the weights'
offset (a multiple of 64) and length; each tensor's channel count; and 16
`u32` words per op (kind, output, two inputs, then per kind:
`cin cout k stride dilation pad relu weights bias` for a convolution). The
fp16 weights follow, each convolution's in ONNX's `[cout][cin][k][k]`
order. Nothing in it is specific to the CPU: the kernels pack weights for
themselves as each layer runs, and a GPU backend can upload them as they
are. `crates/matte/src/format.rs` is the reader, and checks every index.

## How the results compare with IMG.LY's

`run` does what `@imgly/background-removal` 1.7 does around the model, in
the same arithmetic, so the masks match the ones LimeKit made before:
the picture is stretched to 1024 x 1024 by its bilinear sampling (no
half-pixel offset, bytes truncated), normalised as `(v - 128) / 256`, and
the network's output becomes bytes by `trunc(v * 255)` and is stretched
back the same way. `crates/matte/README.md` has the measurements.

## Build it

```
rustup target add wasm32-unknown-unknown wasm32-wasip1-threads
wasm/matte/build.sh        # both builds, the smoke test, the size budgets
```

`matte-threads.wasm` lands at
`target/matte/wasm32-wasip1-threads/release/limetools_matte_wasm.wasm`
(built with `-C target-feature=+simd128` and a 4 GiB maximum memory) and
`matte.wasm` at
`target/matte/wasm32-unknown-unknown/release/limetools_matte_wasm.wasm`.
`smoke.mjs` converts `fixtures/tiny.onnx` (a miniature IS-Net in IMG.LY's
fp16 layout, made by `bench/matte/make_fixture.py`), runs it through the
loader on both builds at 1, 2, 4 and 7 threads, checks the output against
onnxruntime's (`fixtures/tiny-ort.f32`) and that every build and thread
count gives the same bytes, and tests progress, cancelling and errors.

Browsers: Chrome or Edge 91, Firefox 89, Safari 16.4 (SIMD; threads need
shared memory too: Chrome 92, Firefox 89, Safari 16.4). Tested in Firefox
162, Chrome 158 and node 22 and 26.
