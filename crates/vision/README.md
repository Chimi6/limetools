# vision

Small vision networks on the CPU, on the kernels of [`matte`](../matte).
For LimeKit's Sticker Cutout and Photo Booth.

| | network (all Google's, Apache-2.0) | file | one thread, node 26 |
|---|---|--:|--:|
| `Press`: the thing under a press | MagicTouch v1 | 6.2 MB | 108 ms |
| `Person`: the people in a frame | MediaPipe Selfie, landscape | 0.22 MB | 4 ms |
| `Faces`: where faces are, near and far | BlazeFace short and full range | 0.21 + 1.03 MB | 19 ms for both |
| `Mesh`: 478 points on a face, and where to look next | Face Mesh V2 | 2.4 MB | 10 ms |

Measured with a 640 x 360 picture on a shared i7-13700K desktop. 68 MB of
working memory for all five, the same from frame to frame. The module is
133 KB (54 KB gzipped). Networks are converted from TensorFlow Lite by
`wasm/vision/convert.mjs`; none are in this repository or in a release.

They find shapes. None of them can tell who somebody is.

```rust
let mut press = vision::Press::new(&file)?;
press.picture(&rgba, width, height)?;
let mask = press.at(0.5, 0.4)?; // 512 x 512 bytes, the picture squeezed to a square

let found = faces.run(&rgba, width, height, 0.5)?.to_vec();
mesh.run(&rgba, width, height, &found[0].square())?;
let (points, again) = (&mesh.points, mesh.next); // the next frame needs no search
```

## Design

- **A crate of its own.** `matte` is used as it is and not changed, so the
  Background Remover's module stays the same to the byte. From it come the
  packed convolution, resizing, the logistic function and the vectors; new
  here are the depthwise convolution, product, mean, ReLU6, hard swish,
  PReLU, 2 x 2 transposed convolution and TensorFlow's "same" padding.
- **Weights are packed once**, when the network is loaded, and tensors live
  in one arena placed by lifetime. A press allocates only its mask.
- **Fixed sizes.** A file names its input's size, and every other size
  follows from the ops.

## The file, and why it is not trusted

`src/format.rs` describes format version 2. A file states no sizes that the
reader could take on trust: op `i` makes tensor `i + 1` and can only read
those before it, shapes are worked out here, and each op's weights must lie
in the file, whose length must be exactly right. Words an op does not use
must be zero and weights must be numbers. Sides (2048), channels (4096), ops
(1024), outputs (8), arithmetic (60 thousand million multiply-adds) and memory (192 MB
for tensors, 192 MB for unpacked weights)
have limits, checked in 64 bits before anything of that size is made. The
tests set every word of the head and the op table to 13 telling values, do
4,000 rounds of random damage and cut the file at every length; whatever is
not refused must run without a panic. (`matte::format` is version 1.)

## Tests

`cargo test -p limetools-vision`: random networks of every op, at odd sizes
too, against a plain f64 interpreter written from the format's table;
damaged files; the limits. `wasm/vision/smoke.mjs`: the converter and the
module, end to end, on a `.tflite` file it writes itself.

## Against MediaPipe

The same pixels through MediaPipe 1.5's own tasks (CPU, Chrome), 28 photos:
the same faces but for one weak one in a line-up of six; mesh points 0.4% of
the face's height apart in the median photo, 1.1% at worst; person masks 0.98
overlap over union in the median, 0.89 at worst (people far away). What
differs is how the picture is made smaller: each pixel here is the mean of
what it covers, theirs is read at one point.

## Where faces are found less well

4,200 photos of FairFace's validation set (CC BY 4.0), 600 for each of its
seven labels, each photo changed in ways a camera would. The photos had
already been picked by another face detector, so they flatter this one.

- **In ordinary light** the face was found in 99.95% of photos, with no
  difference between skin tones, sexes or ages.
- **In dim light with a noisy picture it is worse for the darkest skin:** the
  mesh lost 12% of faces there, against 3 to 5% for all others; among people
  facing the camera 6%, against under 1%. Points were off by up to 5% of the
  face's height, against 2 to 3%. (Skin measured in the photo as ITA below
  -30, so some of these are lighter people in shade; by the set's own labels,
  Black people facing the camera were lost in 3.7%, all others in 0.5 to
  2.3%.)
- **Faces turned more than 45 degrees** are lost in 11 to 23% of photos, for
  everybody.
- Making the picture brighter first helped in dim, clean pictures and made
  noisy ones worse, so it is not done.

## Next

Threads for `Press`; int8 weights, if a network needs them.
