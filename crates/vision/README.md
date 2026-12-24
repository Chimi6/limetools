# vision

Small vision networks on the CPU, on the kernels of [`matte`](../matte).
For LimeKit's Sticker Cutout, Photo Booth and Document Scanner.

| | network (all Apache-2.0; the last PaddlePaddle's, the others Google's) | file | one thread, node 26 |
|---|---|--:|--:|
| `Press`: the thing under a press | MagicTouch v1 | 6.2 MB | 108 ms |
| `Person`: the people in a frame | MediaPipe Selfie, landscape | 0.22 MB | 4 ms |
| `Faces`: where faces are, near and far | BlazeFace short and full range | 0.21 + 1.03 MB | 19 ms for both |
| `Mesh`: 478 points on a face, and where to look next | Face Mesh V2 | 2.4 MB | 10 ms |
| `Text`: printed text on a page, word by word | PP-OCRv6 tiny, find and read | 0.86 + 1.16 MB | 0.25 s, then about 30 ms a line |

Measured with a 640 x 360 picture on a shared i7-13700K desktop. 68 MB of
working memory for the first five, the same from frame to frame; 120 MB for
text. The module is 194 KB (73 KB gzipped). Networks are converted by
`wasm/vision/convert.mjs` and `convert-text.mjs`; none are in this repository or in a release.

They find shapes and letters. None of them can tell who somebody is.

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
- **Sizes follow from the input's.** A file names it, and every other size
  follows from the ops. `Net::sized` works them out, and checks them, for
  another input: a page of another shape, or a line of another length, runs on
  the weights that are packed already (`Runner::resize`).

## The file, and why it is not trusted

`src/format.rs` describes format version 2. A file states no sizes that the
reader could take on trust: op `i` makes tensor `i + 1` and can only read
those before it, shapes are worked out here, and each op's weights must lie
in the file, whose length must be exactly right. Words an op does not use
must be zero and weights must be numbers. Sides (4096), channels (4096), ops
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

## Text, against the original

The same pixels through onnxruntime and here, seven pages and 84 lines.
**The runtime** is within 5e-5 of a plain float64 reading of the same file
(torch) in the finder's probabilities, and 2.3e-4 in the reader's logits, which
go up to 55. **Rounding the weights to fp16** moves more: a probability of the
finder by up to 0.09 (at the steep edge of a letter), a logit by up to 1.0; the
best letter differs in 9 of 11,765 columns.

What counts is the text. 116 pages through LimeKit's scanner, wrong characters
in %, whole set / middle page, original networks at full precision and with all
characters, then this module:

| | flat scans, 23 languages | phone, 23 languages | small print | two columns | receipts | real phone photos |
|---|--:|--:|--:|--:|--:|--:|
| original | 0.62 / 0.26 | 0.73 / 0.44 | 0.33 / 0.35 | 0.10 / 0.08 | 0.37 / 0.38 | 5.08 / 0.28 |
| here | 0.63 / 0.24 | 0.73 / 0.35 | 0.30 / 0.32 | 0.10 / 0.09 | 0.37 / 0.38 | 5.02 / 0.30 |

Words stand 0.03 of a letter's height from where they were drawn (middle word),
0.07 at the 95th percentile. The real photos are SmartDoc 2015's (CC BY 4.0);
four of 34 are out of focus beyond reading, and `sure` says so.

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
