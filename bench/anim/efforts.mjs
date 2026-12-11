// Size and time of every PNG effort level on one sprite sheet (the
// slowest case of compare.mjs), to tune the levels.
//   node bench/anim/efforts.mjs [wasm]
import { readFileSync } from "node:fs";
import { ImageFx } from "../../wasm/imagefx/imagefx.js";

const fx = await ImageFx.load(readFileSync(process.argv[2] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_imagefx_wasm.wasm", import.meta.url)));
const [w, h, scale] = [128, 96, 4];
let seed = 7;
const rnd = () => ((seed = (seed * 1103515245 + 12345) >>> 0) >>> 16);
const palette = [[0, 0, 0, 0]];
for (let i = 1; i < 32; i++) palette.push([(rnd() * 37) & 255, (rnd() * 91) & 255, (rnd() * 53) & 255, 255]);
const n = 24;
const cols = Math.ceil(Math.sqrt(n));
const W = w * scale, H = h * scale, SW = cols * W, SH = Math.ceil(n / cols) * H;
const sheet = new Uint8Array(SW * SH * 4);
for (let t = 0; t < n; t++) {
  for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) {
    const sx = (x / scale) | 0, sy = (y / scale) | 0;
    let v = 0;
    if (sy > h * 0.75) v = 1 + (((sx >> 1) + t) % 4 + (sy & 1)) % 6;
    if (sy < h * 0.3 && (sx * 7 + sy * 3) % 23 < 9) v = 1 + ((sx + sy) % 31);
    const cx = (w * 0.2 + t * (w * 0.6) / n) | 0, cy = (h * 0.5 + (t % 4 < 2 ? 0 : 1)) | 0;
    const dx = sx - cx, dy = sy - cy;
    if (dx * dx + dy * dy * 1.6 < (w * 0.12) ** 2) v = 1 + ((dx + 3 * dy + 64) % 31);
    if (v === 0 && ((sx + sy) & 1) === 0 && sy > h * 0.6) v = 2;
    sheet.set(palette[v], (((Math.floor(t / cols) * H) + y) * SW + (t % cols) * W + x) * 4);
  }
}
if (process.argv[3]) { (await import("node:fs")).writeFileSync(process.argv[3], sheet); console.log(SW, SH); }
for (let effort = 0; effort <= 9; effort++) {
  const t0 = performance.now();
  const png = fx.encodePng(sheet, SW, SH, { effort });
  console.log(`effort ${effort}: ${png.length} bytes, ${(performance.now() - t0).toFixed(1)} ms`);
}
