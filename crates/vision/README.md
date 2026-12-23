# vision

Small vision networks on the CPU, on the kernels of [`matte`](../matte).
One job in this version: **press** on a thing in a picture and get its
mask. For LimeKit's Sticker Cutout.

- About **0.11 s a press** on one thread (WebAssembly in node 26, a shared
  i7-13700K desktop), 46 MB of working memory.
- **86 KB of WebAssembly** (35 KB gzipped).
- Runs MagicTouch v1 (Google, Apache-2.0), converted by
  `wasm/vision/convert.mjs` to a 6.2 MB file. No weights are in this
  repository or in a release.

```rust
let mut press = vision::Press::new(&file)?;
press.picture(&rgba, width, height)?;
let mask = press.at(0.5, 0.4)?; // 512 x 512 bytes, the picture squeezed to a square
```

## Design

- **A crate of its own.** `matte` is used as it is and not changed, so the
  Background Remover's module stays the same to the byte. From it come the
  packed convolution, resizing, the logistic function and the vectors; new
  here are the depthwise convolution, product, mean, ReLU6 and TensorFlow's
  "same" padding.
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
(1024), arithmetic (60 thousand million multiply-adds) and memory (192 MB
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

## Next

Weights as int8, and more ops (hard-swish, PReLU, padding, max-pooling) for
the Photo Booth's networks: a person mask and faces.
