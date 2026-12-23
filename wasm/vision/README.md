# vision in the browser

`vision.wasm` finds things in pictures inside the visitor's browser: the
thing under a press, the people in a frame of video, faces, and 478 points on
a face. It is 133 KB (54 KB gzipped), one thread, and needs WebAssembly SIMD
(Chrome 91, Firefox 89, Safari 16.4). Each network is a file of its own,
loaded when it is wanted.

```js
// in a worker
import { Vision } from "./vision.js";
const vision = await Vision.load(new URL("./vision.wasm", import.meta.url));
const bytes = async (url) => new Uint8Array(await (await fetch(url)).arrayBuffer());

vision.loadPress(await bytes("press.ltnet"));
vision.picture(ctx.getImageData(0, 0, width, height));
const { mask, side } = vision.press(0.5, 0.4); // side * side bytes

vision.loadPerson(await bytes("person.ltnet"));
const people = vision.person(frame).mask; // 256 * 144 bytes

vision.loadFaces({ near: await bytes("faces-near.ltnet"), far: await bytes("faces-far.ltnet") });
vision.loadMesh(await bytes("mesh.ltnet"));
let square = vision.faces(frame)[0]?.square;
if (square) {
  const face = vision.mesh(null, square); // null: the same pixels again
  square = face.score > 0.5 ? face.next : null; // for the next frame
}
```

## API (`vision.js`)

Pictures are `ImageData` or its like (`{ data, width, height }`, RGBA); `null`
means the pixels of the call before.

- **`Vision.load(source)`**: a URL, a `Response`, an `ArrayBuffer` or a
  `Uint8Array` of `vision.wasm`.
- **`loadPress(file)`, `loadPerson(file)`, `loadFaces({ near, far })`,
  `loadMesh(file)`**: `Uint8Array`s. Each throws when the file is damaged or
  of another kind; there is no network of that kind then.
- **`picture(image)`**, then **`press(x, y)`** in 0..1: `{ mask, side }`, a
  byte a pixel for the picture squeezed to a square.
- **`person(image, into?)`**: `{ mask, width, height }`, a byte a pixel for
  the picture squeezed to 256 x 144.
- **`faces(image, { least }?)`**: best first, at most 16: `score`, the box
  `x, y, width, height`, six `points`, and the `square` for `mesh`. `near`
  finds large faces, turned ones too; `far` finds small ones.
- **`mesh(image, square, into?)`**: `points` (478 times x, y, z in the
  picture's pixels), `score` (below 0.5 there is likely no face), and `next`.
- **`bytes`**, **`version`**.

After the first frame of a size nothing of a frame's or a network's size is
allocated in the module. Points on a face are personal: keep them no longer
than the frame they belong to.

## The networks

`node convert.mjs network.tflite network.ltnet`. All are Google's, from
MediaPipe, Apache-2.0: serve the licence beside them. Their cards rule out
surveillance and recognising people. Weights are copied bit for bit.

| network | from `storage.googleapis.com/mediapipe-models/` | SHA-256 of the `.tflite` | converted |
|---|---|---|---|
| press | `interactive_segmenter/magic_touch/float32/1/magic_touch.tflite` | `e24338a7…` | 6,173,690 bytes, `7ecd755a…` |
| person | `image_segmenter/selfie_segmenter_landscape/float16/1/selfie_segmenter_landscape.tflite` | `490e9ea7…` | 216,954 bytes, `63c5140e…` |
| faces near | `face_detector/blaze_face_short_range/float16/1/blaze_face_short_range.tflite` | `b4578f35…` | 205,508 bytes, `8a9648bc…` |
| faces far | `face_detector/blaze_face_full_range/float16/1/blaze_face_full_range.tflite` | `3698b18f…` | 1,033,258 bytes, `3cb8ea9c…` |
| mesh | `face_landmarks_detector.tflite` in `face_landmarker/face_landmarker/float16/1/face_landmarker.task` (a zip) | `c7d54204…` | 2,410,300 bytes, `0a715d44…` |
