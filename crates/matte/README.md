# matte

A small neural-network runtime for image matting, written from scratch in
Rust: it runs IS-Net (Qin et al., "Highly Accurate Dichotomous Image
Segmentation", ECCV 2022), the network behind `@imgly/background-removal`,
and other models made of the same few operators, on the CPU with 128-bit
SIMD and threads. It replaces onnxruntime-web and IMG.LY's JavaScript for
LimeKit's Background Remover with the same weights and the same masks:

- **2.4 to 3 times faster than onnxruntime-web** on one, four and eight
  threads, in Firefox and Chrome (tables below).
- **174 KB of WebAssembly** (61 KB gzipped) instead of 11.8 MB, and about
  half the page memory: 392 MB of WebAssembly memory for IS-Net at 1024 x
  1024 on 4 threads, 88 MB of it the model.
- **Masks within 2/255** of IMG.LY's pipeline on onnxruntime on 24 test
  pictures; the network's output within 7.9e-4 (mean 1.0e-6), IoU at 0.5
  of 0.99988 or better.

`wasm/matte/README.md` has the browser API; `wasm/matte/convert.mjs` turns
an ONNX file into the runtime's weights format.

```rust
let model = matte::Model::parse(std::fs::read("isnet.matte")?)?;
let mut session = matte::Session::new(model, 8); // threads
let alpha = session.mask_rgba(&rgba, width, height, 0, &mut |done, total| {
    eprintln!("{done}/{total}");
    true // false cancels
})?;
```

## The job

IS-Net is a U-Net of residual U-blocks: 114 convolutions, all 3x3 (one with
stride 2, 23 dilated by 2, 4 or 8), 33 2x2 max-pools, 34 bilinear resizes,
concatenations, additions and a sigmoid; 44.0 M fp16 parameters and 160
GMACs at its fixed 1024 x 1024 input. Nine tenths of the work is in
convolutions at 512, 256 and 128 pixels square with 32 to 1024 channels.

## How it is fast

- **NHWC tensors with zero borders.** A convolution tap's input channels are
  contiguous, and its reads at the edges land in a border that the
  producing layer zeroed, so no kernel checks bounds. Each tensor's border
  is as wide as its widest reader needs (8 for the dilated ones).
- **Winograd F(4x4, 3x3)** (Lavin and Gray 2016) for every 3x3 stride-1
  convolution: 36 multiplies per 4x4 output tile per channel pair instead
  of 144, four times fewer. Each task takes a block of tiles sized to stay
  in L2, transforms its input (vectorised across channels), runs 36 small
  GEMMs on the micro-kernel, and transforms back, adding bias and ReLU as it
  writes. F(2x2, 3x3) is also built in; measured below.
- **An implicit GEMM** for the rest (the stride-2 stem, dilated
  convolutions): no im2col buffer; the micro-kernel's K loop walks taps,
  and per tap the channels that NHWC keeps contiguous.
- **One micro-kernel**, 4 rows by 8 output channels in registers, 4
  broadcast loads and 2 vector loads per 32 multiply-adds: the shape
  XNNPACK found best for WebAssembly SIMD on x86 ("4x8 splat"); wider
  blocks (5x8, 6x8) spill registers in V8 and were 15 and 50% slower.
- **No concatenation is copied** when only convolutions read it (all of
  IS-Net's): the convolution reads its two halves in place.
- **One arena** for all tensors, placed by lifetime (largest first, lowest
  free offset): 203 MB of activations for IS-Net at 1024, where keeping
  every tensor would take several times that.
- **Weights stay fp16** in memory (88 MB). Each layer converts and packs
  its own when it runs (for Winograd, transforms them, vectorised over 8
  output channels), in parallel, into one shared buffer. That is 139 ms of
  a 2.7 s single-thread run natively (it was 375 ms with a scalar f64
  transform), and saves the 176 MB an fp32 copy, or the 700 MB a
  pre-transformed F(4,3) copy, would take.
- **Threads** from a fixed pool (`pool.rs`) that runs one parallel loop at a
  time over an atomic task counter, spinning briefly between layers before
  sleeping, so the next layer usually starts on awake threads. Results do
  not depend on the thread count: every output is computed by one task in a
  fixed order.

Numerics: float32 throughout, with separate multiply and add (baseline
SIMD128 has no fused multiply-add) and our own `exp` for the sigmoid, so
the native SSE build, the one-thread WebAssembly build and the threaded one
give the same bits.

## Speed

IS-Net on a 2000 x 1500 picture (the model at 1024 x 1024), the median of
three runs after loading, including each engine's pre- and post-processing
(IMG.LY's arithmetic for onnxruntime-web, the same done in Rust for matte),
on an i7-13700K desktop shared with other work. onnxruntime-web 1.21.0, the
version `@imgly/background-removal` 1.7 uses, its wasm SIMD + threads build.
`bench/matte/browser.mjs` makes the table.

| browser | threads | onnxruntime-web | matte | matte faster by |
|---|--:|--:|--:|--:|
| Firefox 162 | 1 | 7,046 ms | 2,686 ms | 2.6x |
| Firefox 162 | 4 | 2,259 ms | 827 ms | 2.7x |
| Firefox 162 | 8 | 1,869 ms | 626 ms | 3.0x |
| Chrome 158 | 1 | 7,024 ms | 2,701 ms | 2.6x |
| Chrome 158 | 4 | 2,086 ms | 864 ms | 2.4x |
| Chrome 158 | 8 | 1,668 ms | 586 ms | 2.8x |

The machine is shared, so single runs vary (an earlier matrix, before the
weight packer was vectorised, had matte 1.96 to 3.3 times faster). Memory
in Chrome (`performance.measureUserAgentSpecificMemory`, the whole page
after a run): onnxruntime-web 782 MB and 723 MB at 4 and 8 threads, matte
396 MB and 404 MB. matte's WebAssembly memory is 392 MB at 4 threads (400
at 8): the model (88 MB), the arena (203 MB of tensors, 75.5 MB of packed
weights for the largest layer, 1.8 MB of scratch per thread) and the
picture and mask.

The convolution methods, one thread, WebAssembly in node 26 (V8):

| method | time |
|---|--:|
| implicit GEMM only | 6.65 s |
| Winograd F(2,3) for 3x3 stride 1 | 3.51 s |
| Winograd F(4,3) for 3x3 stride 1 (default) | 2.44 s |
| onnxruntime-web 1.21 (im2col + MLAS GEMM) | 7.18 s |

F(4,3) adds 58 MB of working memory over the implicit GEMM (bigger packed
weights and tile scratch) and stays accurate (below). Micro-kernels of
5x8 and 6x8 were 15% and 50% slower in V8 (register spills).

## Accuracy

`bench/matte/accuracy.mjs` runs 24 pictures drawn by
`bench/matte/make_images.py` (figures with hair-like strands, blobs, boxes,
cylinders, text, on gradients, noise, stripes and bokeh; 333 x 517 to 2048 x
1365) through IMG.LY's pipeline with onnxruntime-web and through matte:

| | max abs difference | mean abs difference | IoU (worst / mean) |
|---|--:|--:|--:|
| network output (0..1, 1024 x 1024) | 7.9e-4 | 1.0e-6 | 0.99988 / 0.99999 at 0.5 |
| final mask (bytes, picture size) | 2/255 | 0.0002/255 | 0.99996 / 1.00000 at 128 |

0.025% of mask bytes differ at all, by one (twice by two). The model
compared with PyTorch in float32 differs from onnxruntime by the same
4.4e-4 on a probe picture, so the remaining difference is float32 rounding
order, not the runtime.

## Size

`matte-threads.wasm` 174,012 bytes (61,473 gzipped), `matte.wasm` (one
thread) 125,127 (45,130), at opt-level 3; the workspace's "s" was both
slower (4.7 s against 2.4 s, one thread) and larger (130,969 bytes).

## Design for a GPU backend

The weights format keeps ONNX's weight layout and the graph as ops over
tensor ids; nothing in it is CPU-specific. `plan.rs` (shapes, lifetimes,
the concatenation rule) is backend-neutral, and the kernels sit behind one
`Step` enum, so a WebGPU backend (WGSL kernels, fp16 storage where
`shader-f16` exists) can take the same plan and upload the weights once.

## Testing

```
cargo test -p limetools-matte     # against a textbook interpreter, every kernel path
wasm/matte/build.sh               # both modules, the smoke test against onnxruntime
node bench/matte/accuracy.mjs ...  # the accuracy table (needs onnxruntime-web, the model)
node bench/matte/browser.mjs ...   # the speed table (Firefox, Chrome)
```

`tests/model.rs` builds random models with the `testkit` feature (never in
the shipped module) and checks the runtime against a plain f64 NCHW
interpreter at odd sizes, with every Winograd setting and thread count,
that threads do not change a bit, cancelling, and that corrupted model
files are refused or run without a panic.

## Credits

Written from scratch; these were studied for their approaches, and none of
their code is used:

- **onnxruntime** (MIT): MLAS's packed-panel SGEMM and its WebAssembly SIMD
  kernel, and the thread pool's partitioning of work; the reference this
  module is measured against. Its graph optimiser's fusing of activations
  into convolutions.
- **XNNPACK** (BSD-3-Clause), the engine of TensorFlow.js's wasm backend:
  NHWC, the micro-kernel shapes for WebAssembly SIMD (4x8 with broadcast
  loads), packing weights with the bias in front, and its indirection
  buffer, here replaced by zero borders.
- **ncnn** (BSD-3-Clause): Winograd F(4,3) and F(6,3) for 3x3 convolutions
  with pre-transformed weights, and choosing the method per layer shape.
- **tract**, **candle** and **burn** (MIT/Apache-2.0): Rust inference
  engines; tract's model of a fixed plan with memory reuse, candle's and
  burn's lean tensor layouts.
- **wonnx** (MIT/Apache-2.0) and TensorFlow.js's WebGPU backend
  (Apache-2.0): one WGSL dispatch per layer, for the planned GPU backend.
- Lavin and Gray, "Fast Algorithms for Convolutional Neural Networks"
  (CVPR 2016), for the Winograd transforms.
- IS-Net (xuebinqin/DIS) and IMG.LY's `@imgly/background-removal` for the
  model and the pre- and post-processing this module reproduces.

What it does differently: it is specialised to the operators matting
networks use, so the whole runtime is 174 KB; it keeps weights in fp16 and
transforms them per layer; it fuses concatenations into the convolutions
that read them; and it uses Winograd F(4,3) in WebAssembly, where the
general engines use im2col GEMM.
