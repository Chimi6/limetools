# vision in the browser

`vision.wasm` finds the thing under a press in a picture, inside the
visitor's browser. It is 86 KB (35 KB gzipped), one thread, and needs
WebAssembly SIMD (Chrome 91, Firefox 89, Safari 16.4).

```js
// in a worker
import { Vision } from "./vision.js";
const vision = await Vision.load(new URL("./vision.wasm", import.meta.url));
vision.loadPress(new Uint8Array(await (await fetch("press.ltnet")).arrayBuffer()));
vision.picture(ctx.getImageData(0, 0, width, height));
const { mask, side } = vision.press(0.5, 0.4); // side * side bytes
```

A press takes about a tenth of a second on a desktop, so use a worker.

## API (`vision.js`)

- **`Vision.load(source)`**: a URL, a `Response`, an `ArrayBuffer` or a
  `Uint8Array` of `vision.wasm`.
- **`loadPress(file)`**: a `Uint8Array` of the network. Throws when the file
  is damaged or another kind; nothing is loaded then.
- **`picture({ data, width, height })`**: RGBA, as `ImageData` has it. The
  network sees 512 x 512, so a copy of about 1024 on the long side does.
- **`press(x, y)`**: in 0..1 of the width and height. `{ mask, side }`: a
  byte a pixel, 0 to 255, for the picture squeezed to a square.
- **`bytes`**, **`version`**.

## The network

`node convert.mjs magic_touch.tflite press.ltnet` converts Google's
[MagicTouch](https://storage.googleapis.com/mediapipe-models/interactive_segmenter/magic_touch/float32/1/magic_touch.tflite)
(SHA-256 `e24338a717c1b7ad8d159666677ef400babb7f33b8ad60c4d96db4ecf694cd25`)
to 6,173,690 bytes, SHA-256
`7ecd755ab090b0aa7166c94635fdf7f228e65c96a8b0078665d2657322035683`. The
weights are copied bit for bit. The model is Apache-2.0: serve its licence
beside it. Its card rules out surveillance and recognising people.
