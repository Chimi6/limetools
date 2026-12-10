// Size and speed of imagefx's PNG, APNG and GIF encoders and decoders
// against the JavaScript libraries Pixel Studio used before (UPNG.js with
// pako, gifenc, gifuct-js), on Pixel Studio-like sprites: small, few
// colours, many frames, transparent backgrounds, colour cycling, a
// translucent shadow, exported at 1x and scaled up.
//
//   node bench/anim/compare.mjs --node-modules path/to/node_modules [--wasm path]
//
// The libraries are test-time comparisons only; nothing of theirs is used
// by the module. Every output is decoded back with imagefx's decoder and
// checked pixel for pixel before it is counted.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { ImageFx } from "../../wasm/imagefx/imagefx.js";

const args = process.argv.slice(2);
const arg = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 ? args[i + 1] : fallback;
};
const nm = arg("node-modules");
if (!nm) throw new Error("--node-modules path (with upng-js, pako, gifenc, gifuct-js) is required");
const wasm = arg("wasm", new URL("../../target/wasm32-unknown-unknown/release/limetools_imagefx_wasm.wasm", import.meta.url));
const require = createRequire(path.join(path.resolve(nm), "noop.js"));
const UPNG = require("upng-js");
const { GIFEncoder } = await import(path.join(path.resolve(nm), "gifenc/dist/gifenc.esm.js"));
const { parseGIF, decompressFrames } = require("gifuct-js");
const fx = await ImageFx.load(readFileSync(wasm));

/** A sprite animation as palette indices + palette (index 0 transparent). */
function sprite(name, w, h, n, colors, opts = {}) {
  let seed = 7;
  const rnd = () => ((seed = (seed * 1103515245 + 12345) >>> 0) >>> 16);
  const palette = [[0, 0, 0, 0]];
  for (let i = 1; i < colors; i++) palette.push([(rnd() * 37) & 255, (rnd() * 91) & 255, (rnd() * 53) & 255, 255]);
  if (opts.shadow) palette.push([0, 0, 0, 96]);
  const frames = [];
  for (let t = 0; t < n; t++) {
    const idx = new Uint8Array(w * h);
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) {
        let v = 0;
        // Ground with a colour-cycled stripe.
        if (y > h * 0.75) v = 1 + ((((x >> 1) + (opts.cycle ? t : 0)) % 4) + (y & 1)) % Math.min(6, colors - 1);
        // Clouds / background detail, still.
        if (opts.background && y < h * 0.3 && ((x * 7 + y * 3) % 23 < 9)) v = 1 + ((x + y) % (colors - 1));
        // The character: a blob that bobs and moves.
        const cx = (w * 0.2 + t * (w * 0.6) / n) | 0, cy = (h * 0.5 + ((t % 4 < 2) ? 0 : 1)) | 0;
        const dx = x - cx, dy = y - cy;
        if (dx * dx + dy * dy * 1.6 < (w * 0.12) ** 2) v = 1 + ((dx + 3 * dy + 64) % (colors - 1));
        if (opts.dither && v === 0 && ((x + y) & 1) === 0 && y > h * 0.6) v = 2;
        if (opts.shadow && y === Math.min(h - 1, cy + ((w * 0.12) | 0) + 1) && Math.abs(dx) < w * 0.1) v = palette.length - 1;
        idx[y * w + x] = v;
      }
    }
    frames.push(idx);
  }
  return { name, w, h, palette, frames, delays: frames.map((_, i) => (i % 3 === 2 ? 120 : 80)) };
}

function toRgba(s, idx, scale = 1) {
  const W = s.w * scale, H = s.h * scale;
  const out = new Uint8Array(W * H * 4);
  for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) out.set(s.palette[idx[((y / scale) | 0) * s.w + ((x / scale) | 0)]], (y * W + x) * 4);
  return out;
}

function time(f, minMs = 300) {
  // Median of runs after a warm-up.
  f();
  const runs = [];
  const start = performance.now();
  while (performance.now() - start < minMs || runs.length < 5) {
    const t0 = performance.now();
    f();
    runs.push(performance.now() - t0);
    if (runs.length > 2000) break;
  }
  runs.sort((a, b) => a - b);
  return runs[runs.length >> 1];
}

const sprites = [
  sprite("icon 16x16, 4 frames, 4 colours", 16, 16, 4, 4),
  sprite("walk 32x32, 8 frames, 8 colours", 32, 32, 8, 8, { cycle: true }),
  sprite("water 64x64, 12 frames, 16 colours, cycling", 64, 64, 12, 16, { cycle: true, background: true }),
  sprite("scene 128x96, 24 frames, 32 colours, dither", 128, 96, 24, 32, { cycle: true, background: true, dither: true }),
  sprite("shadow 48x48, 8 frames, 12 colours + translucent", 48, 48, 8, 12, { cycle: true, shadow: true }),
];

const same = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);
const sameVisible = (a, b) => {
  for (let i = 0; i < a.length; i += 4) {
    if (a[i + 3] === 0 && b[i + 3] === 0) continue;
    if (a[i] !== b[i] || a[i + 1] !== b[i + 1] || a[i + 2] !== b[i + 2] || a[i + 3] !== b[i + 3]) return false;
  }
  return true;
};
/** Frames expanded by delay (10 ms steps), to compare files that merged frames. */
const timeline = (frames, delays) => frames.flatMap((f, i) => Array.from({ length: Math.max(1, Math.round(delays[i] / 10)) }, () => f));
function checkFrames(label, decoded, want, delays, visibleOnly) {
  const a = timeline(decoded.frames.map((f) => f.rgba), decoded.frames.map((f) => f.delay));
  const b = timeline(want, delays);
  const eq = visibleOnly ? sameVisible : same;
  if (a.length !== b.length || !a.every((f, i) => eq(f, b[i]))) throw new Error(`${label}: decoded frames differ`);
}

const rows = [];
const row = (sprite, what, lib, bytes, ms) => rows.push({ sprite, what, lib, bytes, ms });

for (const s of sprites) {
  for (const scale of [1, 4]) {
    const label = `${s.name}${scale > 1 ? ` @${scale}x` : ""}`;
    const W = s.w * scale, H = s.h * scale;
    const rgba = s.frames.map((f) => toRgba(s, f, scale));
    const transparent = rgba.map((f) => f); // already zero for index 0

    // APNG: UPNG.encode(frames, w, h, 0, delays) is what Pixel Studio called.
    let upng;
    const upngMs = time(() => { upng = new Uint8Array(UPNG.encode(transparent.map((f) => f.slice().buffer), W, H, 0, s.delays)); });
    row(label, "APNG encode", "UPNG.js", upng.length, upngMs);
    for (const effort of [6, 9]) {
      let ours;
      const ms = time(() => {
        const a = fx.createApng(W, H, { effort });
        rgba.forEach((f, i) => a.addFrame(f, { delay: s.delays[i] }));
        ours = a.finish();
      });
      checkFrames(`${label} apng`, fx.decode(ours), rgba, s.delays, false);
      row(label, "APNG encode", `imagefx effort ${effort}`, ours.length, ms);
    }

    // APNG decode.
    let ourApng;
    {
      const a = fx.createApng(W, H, { effort: 9 });
      rgba.forEach((f, i) => a.addFrame(f, { delay: s.delays[i] }));
      ourApng = a.finish();
    }
    row(label, "APNG decode", "UPNG.js", ourApng.length, time(() => { const img = UPNG.decode(ourApng.slice().buffer); UPNG.toRGBA8(img); }));
    row(label, "APNG decode", "imagefx", ourApng.length, time(() => fx.decode(ourApng)));

    if (scale === 1) {
      // GIF: indices straight in, index 0 transparent (Pixel Studio's use).
      const table = s.palette.map((c) => [c[0], c[1], c[2]]);
      let gifencBytes;
      const gMs = time(() => {
        const enc = GIFEncoder();
        s.frames.forEach((idx, i) => enc.writeFrame(idx, s.w, s.h, { palette: table, delay: s.delays[i], transparent: true, transparentIndex: 0 }));
        enc.finish();
        gifencBytes = enc.bytes();
      });
      row(label, "GIF encode", "gifenc", gifencBytes.length, gMs);
      let ours;
      const oMs = time(() => {
        const g = fx.createIndexedGif(s.w, s.h, { palette: table, transparentIndex: 0 });
        s.frames.forEach((idx, i) => g.addFrame(idx, { delay: s.delays[i] }));
        ours = g.finish();
      });
      // The GIF has 1-bit alpha: compare visible pixels with the shadow made opaque.
      const flat = s.frames.map((idx) => {
        const out = new Uint8Array(s.w * s.h * 4);
        idx.forEach((v, i) => { if (v !== 0) out.set([...table[v], 255], i * 4); });
        return out;
      });
      checkFrames(`${label} gif`, fx.decode(ours), flat, s.delays, true);
      row(label, "GIF encode", "imagefx", ours.length, oMs);

      // GIF decode of gifenc's file (what users import): gifuct + compositing as Pixel Studio did.
      const g = gifencBytes;
      const gifuct = () => {
        const gif = parseGIF(g.slice().buffer);
        const parsed = decompressFrames(gif, true);
        const w = gif.lsd.width, h = gif.lsd.height;
        return parsed.map((fr) => {
          const full = new Uint8ClampedArray(w * h * 4);
          const { dims, patch } = fr;
          for (let y = 0; y < dims.height; y++) for (let x = 0; x < dims.width; x++) {
            const si = (y * dims.width + x) * 4, di = ((dims.top + y) * w + (dims.left + x)) * 4;
            full[di] = patch[si]; full[di + 1] = patch[si + 1]; full[di + 2] = patch[si + 2]; full[di + 3] = patch[si + 3];
          }
          return full;
        });
      };
      row(label, "GIF decode", "gifuct-js", g.length, time(gifuct));
      row(label, "GIF decode", "imagefx", g.length, time(() => fx.decode(g)));
    }

    // Sprite sheet (one PNG of every frame in a grid).
    const cols = Math.ceil(Math.sqrt(rgba.length)), rowsN = Math.ceil(rgba.length / cols);
    const SW = cols * W, SH = rowsN * H;
    const sheet = new Uint8Array(SW * SH * 4);
    rgba.forEach((f, i) => {
      const ox = (i % cols) * W, oy = Math.floor(i / cols) * H;
      for (let y = 0; y < H; y++) sheet.set(f.subarray(y * W * 4, (y + 1) * W * 4), ((oy + y) * SW + ox) * 4);
    });
    let upngSheet;
    row(label, "sheet PNG encode", "UPNG.js", 0, time(() => { upngSheet = new Uint8Array(UPNG.encode([sheet.slice().buffer], SW, SH, 0)); }));
    rows[rows.length - 1].bytes = upngSheet.length;
    for (const effort of [6, 9]) {
      let ours;
      const ms = time(() => { ours = fx.encodePng(sheet, SW, SH, { effort }); });
      const back = fx.decode(ours);
      if (!same(back.frames[0].rgba, sheet)) throw new Error(`${label} sheet: pixels differ`);
      row(label, "sheet PNG encode", `imagefx effort ${effort}`, ours.length, ms);
    }
  }
}

// Print a table: per sprite and task, bytes and ms, and imagefx vs the library.
const groups = new Map();
for (const r of rows) {
  const k = `${r.sprite}|${r.what}`;
  if (!groups.has(k)) groups.set(k, []);
  groups.get(k).push(r);
}
console.log("| sprite | task | library | bytes | ms | imagefx | bytes | ms |");
console.log("|---|---|---|--:|--:|---|--:|--:|");
const totals = {};
for (const [k, rs] of groups) {
  const [sp, what] = k.split("|");
  const base = rs[0];
  for (const r of rs.slice(1)) {
    console.log(`| ${sp} | ${what} | ${base.lib} | ${base.bytes} | ${base.ms.toFixed(3)} | ${r.lib} | ${r.bytes} | ${r.ms.toFixed(3)} |`);
    const t = (totals[`${what} | ${r.lib}`] ??= { lb: 0, ob: 0, lms: 0, oms: 0, n: 0, lib: base.lib });
    t.lb += base.bytes; t.ob += r.bytes; t.lms += base.ms; t.oms += r.ms; t.n++;
  }
}
console.log("\n| task | ours | vs | bytes (sum) | ms (sum) |");
console.log("|---|---|---|--:|--:|");
for (const [k, t] of Object.entries(totals)) {
  const enc = !k.includes("decode");
  console.log(`| ${k.split(" | ")[0]} | ${k.split(" | ")[1]} | ${t.lib} | ${enc ? `${t.ob} vs ${t.lb} (${((t.ob / t.lb - 1) * 100).toFixed(1)}%)` : "-"} | ${t.oms.toFixed(2)} vs ${t.lms.toFixed(2)} (${(t.lms / t.oms).toFixed(1)}x) |`);
}
