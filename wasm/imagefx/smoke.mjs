// Proves the module in the browser's execution model under node: loads it,
// writes GIFs from RGBA and indexed frames, decodes them back (gifdecode.mjs)
// and checks frames, delays, sizes and pixels; quantises and remaps single
// images; writes PNGs and APNGs and decodes them (and the GIFs) with the
// module's own decoder, pixel for pixel; checks errors and the speed of a
// 480x270 video frame.
// Run from the repository root after building for wasm32.
import { readFileSync } from "node:fs";
import { DITHER, ImageFx } from "./imagefx.js";
import { decodeGif } from "./gifdecode.mjs";

const wasmPath = process.argv[2] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_imagefx_wasm.wasm", import.meta.url);
const fx = await ImageFx.load(readFileSync(wasmPath));
const failures = [];
const check = (condition, what) => { if (!condition) failures.push(what); };

const cargoVersion = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];
check(fx.version === cargoVersion, `version ${fx.version} vs Cargo.toml ${cargoVersion}`);
check(DITHER.length === 5, "five dither names");

/** A photo-like frame: gradients, moving discs, a little noise. */
function frame(w, h, t) {
  const px = new Uint8ClampedArray(w * h * 4);
  let seed = 1234 + t;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const i = (y * w + x) * 4;
      const u = x / w, v = y / h;
      let c = [40 + 180 * v, 90 + 100 * u, 200 - 120 * v];
      const cx = 0.5 + 0.3 * Math.cos(t * 0.2), cy = 0.5 + 0.3 * Math.sin(t * 0.2);
      if ((u - cx) ** 2 * 4 + (v - cy) ** 2 < 0.02) c = [230, 40, 40];
      seed = (seed * 1103515245 + 12345) >>> 0;
      const n = ((seed >>> 24) - 128) * 0.03;
      px[i] = c[0] + n; px[i + 1] = c[1] + n; px[i + 2] = c[2] + n; px[i + 3] = 255;
    }
  }
  return px;
}

function psnr(a, b) {
  let se = 0, n = 0;
  for (let i = 0; i < a.length; i += 4) for (let c = 0; c < 3; c++) { se += (a[i + c] - b[i + c]) ** 2; n++; }
  return se === 0 ? 100 : 10 * Math.log10((255 * 255) / (se / n));
}

// An RGBA animation, every dither, both palette modes; streamed with take().
for (const dither of DITHER) {
  for (const palette of ["global", "per-frame"]) {
    const [w, h, n] = [96, 54, 8];
    const frames = Array.from({ length: n }, (_, t) => frame(w, h, t));
    const gif = fx.createGif(w, h, { dither, palette });
    for (const f of frames) gif.observe(f);
    const parts = [];
    frames.forEach((f, t) => { gif.addFrame(f, { delay: t % 3 === 2 ? 66 : 67 }); parts.push(gif.take()); });
    parts.push(gif.finish());
    const bytes = new Uint8Array(parts.reduce((s, p) => s + p.length, 0));
    let o = 0;
    for (const p of parts) { bytes.set(p, o); o += p.length; }
    const d = decodeGif(bytes);
    check(d.width === w && d.height === h, `${dither}/${palette}: size ${d.width}x${d.height}`);
    check(d.repeat === 0, `${dither}/${palette}: loops forever`);
    check(d.frames.length >= n - 1 && d.frames.length <= n, `${dither}/${palette}: ${d.frames.length} frames`);
    const total = d.frames.reduce((s, f) => s + f.delay, 0);
    check(total === Math.round((67 * 5 + 66 * 3) / 10) || Math.abs(total - 53) <= 1, `${dither}/${palette}: total delay ${total} cs`);
    const q = psnr(frames[n - 1], d.frames[d.frames.length - 1].rgba);
    check(q > 28, `${dither}/${palette}: last frame PSNR ${q.toFixed(1)}`);
    check(d.frames.every((f) => f.localPalette === (palette === "per-frame")), `${dither}/${palette}: palette placement`);
  }
}

// Zero-copy frames: written straight into the module's buffer.
{
  const [w, h] = [32, 16];
  const gif = fx.createGif(w, h, { repeat: -1 });
  for (let t = 0; t < 3; t++) {
    gif.frame().set(frame(w, h, t));
    gif.addFrame(undefined, { delay: 100 });
  }
  const d = decodeGif(gif.finish());
  check(d.frames.length === 3 && d.repeat === null, `zero-copy frames: ${d.frames.length}, repeat ${d.repeat}`);
}

// Indexed frames (pixel art): exact colours, transparency, disposal.
{
  const [w, h] = [12, 8];
  const palette = [[0, 0, 0], [255, 0, 0], [0, 255, 0], [9, 9, 9]];
  const t = 3;
  const gif = fx.createIndexedGif(w, h, { palette, transparentIndex: t, repeat: 2 });
  const f0 = new Uint8Array(w * h).fill(t);
  for (let i = 0; i < 20; i++) f0[i] = 1;
  const f1 = new Uint8Array(w * h).fill(t);
  for (let i = 40; i < 60; i++) f1[i] = 2;
  gif.addFrame(f0, { delay: 120 });
  gif.addFrame(f1, { delay: 120 });
  gif.addFrame(f1, { delay: 80 }); // merged into the previous frame
  const d = decodeGif(gif.finish());
  check(d.repeat === 2, `indexed: repeat ${d.repeat}`);
  check(d.frames.length === 2, `indexed: ${d.frames.length} frames`);
  check(d.frames[0].delay === 12 && d.frames[1].delay === 20, `indexed: delays ${d.frames.map((f) => f.delay)}`);
  const expect = (idx) => Array.from(idx).flatMap((v) => (v === t ? [0, 0, 0, 0] : [...palette[v], 255]));
  const same = (a, b) => a.every((v, i) => v === b[i] || (a[i - (i % 4) + 3] === 0 && b[i - (i % 4) + 3] === 0));
  check(same(Array.from(d.frames[0].rgba), expect(f0)), "indexed: frame 0 pixels");
  check(same(Array.from(d.frames[1].rgba), expect(f1)), "indexed: frame 1 pixels (old pixels cleared)");
}

// One image: quantise, then remap to the same palette exactly.
{
  const [w, h] = [64, 40];
  const img = { data: frame(w, h, 3), width: w, height: h };
  img.data[3] = 0;
  const q = fx.quantize(img, { colors: 24, dither: "none" });
  check(q.palette.length / 4 <= 24 && q.transparentIndex === q.palette.length / 4 - 1, `quantize: ${q.palette.length / 4} colours, transparent ${q.transparentIndex}`);
  check(q.indices.length === w * h && q.indices[0] === q.transparentIndex, "quantize: indices");
  const rgba = new Uint8Array(w * h * 4);
  q.indices.forEach((v, i) => rgba.set(q.palette.subarray(v * 4, v * 4 + 4), i * 4));
  const opaque = q.palette.subarray(0, q.palette.length - 4);
  const r = fx.remap(rgba, w, h, opaque, { paletteFormat: "rgba" });
  check(r.exact && r.indices.every((v, i) => v === q.indices[i]), "remap: exact round trip");
  const few = fx.quantize(new Uint8Array(16).fill(200), 2, 2);
  check(few.exact && few.palette.length === 4, "quantize: one colour is exact");
}

// PNG and APNG: lossless, decoded back with the module's own decoder.
{
  const [w, h, n] = [24, 16, 6];
  const pal = [[0, 0, 0, 0], [24, 20, 37, 255], [229, 59, 68, 255], [254, 174, 52, 255], [0, 0, 0, 96]];
  const frames = Array.from({ length: n }, (_, t) => {
    const px = new Uint8Array(w * h * 4);
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
      let c = y > 12 ? pal[1 + ((x + t) % 3)] : pal[0];
      if (x >= t * 3 && x < t * 3 + 4 && y > 4 && y < 9) c = pal[2];
      if (y === 10 && x === t) c = pal[4];
      px.set(c, (y * w + x) * 4);
    }
    return px;
  });
  for (const effort of [0, 6, 9]) {
    const apng = fx.createApng(w, h, { effort, repeat: 1 });
    frames.forEach((f) => apng.addFrame(f, { delay: 90 }));
    const bytes = apng.finish();
    const d = fx.decode(bytes);
    check(d.format === "png" && d.width === w && d.height === h && d.repeat === 1, `apng ${effort}: header ${d.format} ${d.width}x${d.height} repeat ${d.repeat}`);
    check(d.frames.length === n && d.frames.every((f) => f.delay === 90), `apng ${effort}: ${d.frames.length} frames`);
    check(d.frames.every((f, i) => f.rgba.every((v, k) => v === frames[i][k])), `apng ${effort}: pixels exact`);
  }
  const png = fx.encodePng(frames[2], w, h, { effort: 9, palette: pal });
  const back = fx.decode(png);
  check(back.frames.length === 1 && back.frames[0].rgba.every((v, k) => v === frames[2][k]), "png: pixels exact");
  check(png[25] === 3, `png: palette colour type (${png[25]})`);
  // Indexed frames with an exact palette.
  const idx = new Uint8Array(w * h).map((_, i) => i % 3);
  const ip = fx.createApng(w, h, { indexed: true, palette: pal });
  ip.addFrame(idx, { delay: 50 });
  const one = fx.decode(ip.finish());
  check(one.frames[0].rgba.every((v, k) => v === pal[idx[k >> 2]][k & 3]), "indexed png: pixels exact");
  // A true-colour photo-like frame.
  const photo = frame(64, 40, 1);
  const tc = fx.decode(fx.encodePng(photo, 64, 40));
  check(tc.frames[0].rgba.every((v, k) => v === photo[k]), "true-colour png: pixels exact");
}

// GIF decoding: composited frames match the test decoder; raw frames too.
{
  const [w, h] = [12, 8];
  const palette = [[0, 0, 0], [255, 0, 0], [0, 255, 0], [9, 9, 9]];
  const gif = fx.createIndexedGif(w, h, { palette, transparentIndex: 3, repeat: 4 });
  const f0 = new Uint8Array(w * h).map((_, i) => (i < 30 ? 1 : 3));
  const f1 = new Uint8Array(w * h).map((_, i) => (i % 5 === 0 ? 2 : 3));
  gif.addFrame(f0, { delay: 70 });
  gif.addFrame(f1, { delay: 130 });
  const bytes = gif.finish();
  const ours = fx.decode(bytes);
  const ref = decodeGif(bytes);
  check(ours.format === "gif" && ours.repeat === 4 && ours.frames.length === ref.frames.length, `gif decode: ${ours.frames.length} frames, repeat ${ours.repeat}`);
  check(ours.frames.every((f, i) => f.rgba.every((v, k) => v === ref.frames[i].rgba[k]) && f.delay === ref.frames[i].delay * 10), "gif decode: same pixels and delays as the test decoder");
  const raw = fx.decode(bytes, { raw: true });
  check(raw.frames[0].indices.length === raw.frames[0].width * raw.frames[0].height && raw.frames[0].palette.length >= 9, "gif raw: indices and palette");
  let threw = false;
  try { fx.decode(new Uint8Array([1, 2, 3])); } catch { threw = true; }
  check(threw, "decode: garbage throws");
  // Truncated files never crash the module.
  for (let cut = 6; cut < bytes.length; cut += 7) {
    try { fx.decode(bytes.subarray(0, cut)); } catch (e) { check(e instanceof RangeError, `truncated gif ${cut}: ${e.message}`); }
  }
}

// Errors.
{
  let threw = false;
  try { fx.quantize(new Uint8Array(10), 4, 4); } catch { threw = true; }
  check(threw, "wrong buffer size throws");
  threw = false;
  try { fx.createGif(4, 4, { dither: "sparkle" }); } catch { threw = true; }
  check(threw, "unknown dither throws");
  threw = false;
  const g = fx.createGif(4, 4);
  g.finish();
  try { g.addFrame(new Uint8Array(64)); } catch { threw = true; }
  check(threw, "a finished writer throws");
}

// Lossy: smaller, the same frames and timing; a bad amount throws.
{
  const [w, h, n] = [160, 90, 12];
  const frames = Array.from({ length: n }, (_, t) => frame(w, h, t));
  const make = (lossy, palette) => {
    const gif = fx.createGif(w, h, { lossy, palette });
    for (const f of frames) gif.observe(f);
    for (const f of frames) gif.addFrame(f, { delay: 70 });
    return gif.finish();
  };
  for (const palette of ["global", "per-frame"]) {
    const [plain, lossy] = [make(0, palette), make(100, palette)];
    check(lossy.length < plain.length * 0.8, `lossy ${palette}: ${lossy.length} of ${plain.length} bytes`);
    const back = fx.decode(lossy);
    check(back.frames.reduce((s, f) => s + f.delay, 0) === n * 70, `lossy ${palette} keeps the timing`);
  }
  let threw = false;
  try { fx.createGif(4, 4, { lossy: 201 }); } catch { threw = true; }
  check(threw, "lossy above 200 throws");
}

// Speed: a 5 s, 15 fps clip at 480x270 (75 frames), the Video to GIF case.
// The budget is generous for CI machines; the README has the real numbers.
{
  const [w, h, n] = [480, 270, 75];
  const frames = Array.from({ length: n }, (_, t) => frame(w, h, t));
  const t0 = performance.now();
  const gif = fx.createGif(w, h);
  for (const f of frames) gif.observe(f);
  let bytes = 0;
  for (const f of frames) { gif.addFrame(f, { delay: 67 }); bytes += gif.take().length; }
  bytes += gif.finish().length;
  const ms = performance.now() - t0;
  console.log(`480x270, 75 frames: ${ms.toFixed(0)} ms (${(ms / n).toFixed(1)} ms a frame), ${bytes} bytes`);
  check(ms < 15000, `480x270 x 75 took ${ms.toFixed(0)} ms`);
}

if (failures.length) {
  console.error(`smoke test failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log("smoke test passed");
