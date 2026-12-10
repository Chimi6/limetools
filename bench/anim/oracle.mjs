// Writes PNGs, APNGs and GIFs with imagefx, plus the RGBA every frame must
// show, for an independent decoder to check (oracle.py: Pillow; the
// LimeKit headless run: Firefox).
//   node bench/anim/oracle.mjs out-dir [wasm]
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { ImageFx } from "../../wasm/imagefx/imagefx.js";

const dir = process.argv[2];
if (!dir) throw new Error("usage: node bench/anim/oracle.mjs out-dir [wasm]");
mkdirSync(dir, { recursive: true });
const fx = await ImageFx.load(readFileSync(process.argv[3] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_imagefx_wasm.wasm", import.meta.url)));

let seed = 3;
const rnd = () => ((seed = (seed * 1103515245 + 12345) >>> 0) >>> 16);
function frames(w, h, n, kind) {
  const pal = [[0, 0, 0, 0], [24, 20, 37, 255], [229, 59, 68, 255], [254, 174, 52, 255], [99, 199, 77, 255], [0, 0, 0, 96]];
  return Array.from({ length: n }, (_, t) => {
    const px = new Uint8Array(w * h * 4);
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
      let c;
      if (kind === "photo") c = [(x * 5 + t * 9) & 255, (y * 7) & 255, (x * y + t) & 255, 255];
      else if (kind === "translucent") c = [(x * 13) & 255, (y * 29) & 255, t * 40, (x + y + t) % 3 === 0 ? 0 : 128 + ((x * y) & 127)];
      else {
        c = y > h - 4 ? pal[1 + ((x + t) % 4)] : pal[0];
        if (x >= t * 2 && x < t * 2 + 5 && y > 3 && y < 9) c = pal[2 + (t % 2)];
        if (kind === "shadow" && y === 10 && x >= t * 2 && x < t * 2 + 5) c = pal[5];
        if (t % 3 === 1 && x < 3 && y < 3) c = pal[4];
      }
      px.set(c, (y * w + x) * 4);
    }
    return px;
  });
}

const cases = [];
const add = (name, bytes, w, h, fs, delays) => {
  writeFileSync(path.join(dir, name), bytes);
  const expect = new Uint8Array(fs.length * w * h * 4);
  fs.forEach((f, i) => expect.set(f, i * w * h * 4));
  writeFileSync(path.join(dir, `${name}.rgba`), expect);
  cases.push({ name, width: w, height: h, frames: fs.length, delays });
};
for (const [kind, w, h, n] of [["sprite", 24, 16, 8], ["shadow", 24, 16, 8], ["photo", 40, 30, 5], ["translucent", 33, 17, 4]]) {
  const fs = frames(w, h, n, kind);
  const delays = fs.map((_, i) => 60 + 20 * (i % 3));
  for (const effort of [1, 6, 9]) {
    const a = fx.createApng(w, h, { effort });
    fs.forEach((f, i) => a.addFrame(f, { delay: delays[i] }));
    add(`${kind}-e${effort}.png`, a.finish(), w, h, fs, delays);
  }
  add(`${kind}-still.png`, fx.encodePng(fs[0], w, h, { effort: 9 }), w, h, [fs[0]], [0]);
  if (kind === "sprite" || kind === "shadow") {
    // GIF: 1-bit alpha, so the shadow is drawn opaque black in the expectation.
    const pal = [];
    const idx = fs.map((f) => {
      const out = new Uint8Array(w * h);
      for (let i = 0; i < w * h; i++) {
        const a = f[i * 4 + 3];
        if (a === 0) { out[i] = 0; continue; }
        const key = `${f[i * 4]},${f[i * 4 + 1]},${f[i * 4 + 2]}`;
        let k = pal.indexOf(key);
        if (k < 0) { pal.push(key); k = pal.length - 1; }
        out[i] = k + 1;
      }
      return out;
    });
    const table = [[0, 0, 0], ...pal.map((k) => k.split(",").map(Number))];
    const g = fx.createIndexedGif(w, h, { palette: table, transparentIndex: 0 });
    idx.forEach((f, i) => g.addFrame(f, { delay: delays[i] }));
    const opaque = idx.map((f) => {
      const out = new Uint8Array(w * h * 4);
      f.forEach((v, i) => { if (v) out.set([...table[v], 255], i * 4); });
      return out;
    });
    add(`${kind}.gif`, g.finish(), w, h, opaque, delays);
  }
}
writeFileSync(path.join(dir, "cases.json"), JSON.stringify(cases, null, 1));
console.log(`${cases.length} files in ${dir}`);
