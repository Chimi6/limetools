// Test-time comparison of the imagefx GIF encoder with other encoders, on
// the same RGBA frames: file size, time, and quality of what a viewer sees
// (every GIF is decoded and composited by ../../wasm/imagefx/gifdecode.mjs,
// its frames laid on the source's timeline by their delays).
//
//   node bench/gif/compare.mjs [--video name=file.mp4 ...] [--wasm imagefx.wasm]
//                              [--gifenc path/to/gifenc.esm.js] [--width 480]
//                              [--seconds 5] [--fps 15] [--out bench/out/gif]
//
// Clips: FFmpeg's `mandelbrot` and `testsrc2` sources, plus every --video
// (cut to --seconds, scaled to --width, at --fps). Encoders, each run when
// it is installed (none ship with limetools):
//
// - imagefx (the WebAssembly module under node, default options)
// - ffmpeg palettegen + paletteuse, as LimeKit's Video to GIF called it, and
//   tuned (stats_mode=diff, diff_mode=rectangle)
// - ImageMagick (`magick ... -layers optimize`)
// - gifenc (--gifenc, or GIFENC=...): one palette from all frames with
//   `quantize`, `applyPalette` per frame
// - gifski and gifsicle (-O3 over FFmpeg's GIF), if on the PATH
//
// Quality: PSNR (RGB) and mean CIEDE2000, both per pixel and after a 3x3
// blur of both images (what the eye sees from a normal distance: dither
// patterns average out).

import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ImageFx } from "../../wasm/imagefx/imagefx.js";
import { decodeGif } from "../../wasm/imagefx/gifdecode.mjs";

const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : fallback;
};
const all = (name) => args.flatMap((a, i) => (a === name ? [args[i + 1]] : []));
const width = Number(opt("--width", 480));
const seconds = Number(opt("--seconds", 5));
const fps = Number(opt("--fps", 15));
const out = opt("--out", new URL("../out/gif/", import.meta.url).pathname);
const wasmPath = opt("--wasm", new URL("../../target/wasm32-unknown-unknown/release/limetools_imagefx_wasm.wasm", import.meta.url).pathname);
const gifencPath = opt("--gifenc", process.env.GIFENC);
mkdirSync(out, { recursive: true });

const has = (cmd) => spawnSync(cmd, ["--version"], { stdio: "ignore" }).status === 0 || spawnSync(cmd, ["-version"], { stdio: "ignore" }).status === 0;
if (!has("ffmpeg")) {
  console.error("ffmpeg is needed to make the clips");
  process.exit(2);
}

// ---- Clips: raw RGBA frames ----
const frameCount = Math.round(seconds * fps);
const clips = [];
function clip(name, input) {
  const raw = join(out, `${name}.rgba`);
  const height = Math.round((width * 9) / 16 / 2) * 2;
  execFileSync("ffmpeg", ["-v", "error", "-y", ...input, "-vf", `fps=${fps},scale=${width}:${height}:flags=lanczos`, "-frames:v", String(frameCount), "-f", "rawvideo", "-pix_fmt", "rgba", raw]);
  const data = readFileSync(raw);
  const n = data.length / (width * height * 4);
  clips.push({ name, raw, width, height, frames: Array.from({ length: n }, (_, k) => data.subarray(k * width * height * 4, (k + 1) * width * height * 4)) });
}
clip("mandelbrot", ["-f", "lavfi", "-i", `mandelbrot=s=${width}x${Math.round((width * 9) / 16)}:rate=${fps}:end_scale=0.05`]);
clip("testsrc2", ["-f", "lavfi", "-i", `testsrc2=s=${width}x${Math.round((width * 9) / 16)}:rate=${fps}`]);
for (const v of all("--video")) {
  const [name, file] = v.includes("=") ? v.split("=") : [v.replace(/.*\//, "").replace(/\..*/, ""), v];
  clip(name, ["-i", file]);
}

// ---- Metrics ----
function lab(r, g, b) {
  const lin = (v) => ((v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  const [R, G, B] = [lin(r), lin(g), lin(b)];
  const f = (t) => (t > 216 / 24389 ? Math.cbrt(t) : ((24389 / 27) * t + 16) / 116);
  const x = f((0.4124564 * R + 0.3575761 * G + 0.1804375 * B) / 0.95047);
  const y = f(0.2126729 * R + 0.7151522 * G + 0.072175 * B);
  const z = f((0.0193339 * R + 0.119192 * G + 0.9503041 * B) / 1.08883);
  return [116 * y - 16, 500 * (x - y), 200 * (y - z)];
}
function de2000([l1, a1, b1], [l2, a2, b2]) {
  const rad = Math.PI / 180;
  const c1 = Math.hypot(a1, b1), c2 = Math.hypot(a2, b2), cm = (c1 + c2) / 2;
  const g = 0.5 * (1 - Math.sqrt(cm ** 7 / (cm ** 7 + 25 ** 7)));
  const a1p = (1 + g) * a1, a2p = (1 + g) * a2;
  const c1p = Math.hypot(a1p, b1), c2p = Math.hypot(a2p, b2);
  const h = (b, a) => (a === 0 && b === 0 ? 0 : ((Math.atan2(b, a) / rad) + 360) % 360);
  const h1 = h(b1, a1p), h2 = h(b2, a2p);
  let dh = c1p * c2p === 0 ? 0 : h2 - h1;
  if (dh > 180) dh -= 360; else if (dh < -180) dh += 360;
  const dH = 2 * Math.sqrt(c1p * c2p) * Math.sin((dh * rad) / 2);
  const lm = (l1 + l2) / 2, cmp = (c1p + c2p) / 2;
  let hm = h1 + h2;
  if (c1p * c2p !== 0) hm = Math.abs(h1 - h2) <= 180 ? hm / 2 : hm < 360 ? (hm + 360) / 2 : (hm - 360) / 2;
  const t = 1 - 0.17 * Math.cos((hm - 30) * rad) + 0.24 * Math.cos(2 * hm * rad) + 0.32 * Math.cos((3 * hm + 6) * rad) - 0.2 * Math.cos((4 * hm - 63) * rad);
  const rc = 2 * Math.sqrt(cmp ** 7 / (cmp ** 7 + 25 ** 7));
  const sl = 1 + (0.015 * (lm - 50) ** 2) / Math.sqrt(20 + (lm - 50) ** 2), sc = 1 + 0.045 * cmp, sh = 1 + 0.015 * cmp * t;
  const rt = -Math.sin(2 * 30 * Math.exp(-(((hm - 275) / 25) ** 2)) * rad) * rc;
  return Math.sqrt(((l2 - l1) / sl) ** 2 + ((c2p - c1p) / sc) ** 2 + (dH / sh) ** 2 + rt * ((c2p - c1p) / sc) * (dH / sh));
}
const labCache = new Map();
const labOf = (r, g, b) => {
  const k = (r << 16) | (g << 8) | b;
  let v = labCache.get(k);
  if (!v) labCache.set(k, (v = lab(r, g, b)));
  return v;
};
function blur(img, w, h) {
  const o = new Uint8Array(w * h * 3);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    let r = 0, g = 0, b = 0, n = 0;
    for (let dy = -1; dy <= 1; dy++) for (let dx = -1; dx <= 1; dx++) {
      const xx = x + dx, yy = y + dy;
      if (xx < 0 || yy < 0 || xx >= w || yy >= h) continue;
      const i = (yy * w + xx) * 4;
      r += img[i]; g += img[i + 1]; b += img[i + 2]; n++;
    }
    const j = (y * w + x) * 3;
    o[j] = Math.round(r / n); o[j + 1] = Math.round(g / n); o[j + 2] = Math.round(b / n);
  }
  return o;
}
function quality(c, gif) {
  const d = decodeGif(gif);
  if (d.width !== c.width || d.height !== c.height) throw new Error(`size ${d.width}x${d.height}`);
  const starts = [];
  let t = 0;
  for (const f of d.frames) { starts.push(t); t += Math.max(2, f.delay) * 10; }
  let psnr = 0, dePix = 0, deBlur = 0;
  // Every frame for PSNR; every third for CIEDE2000 (slow in JavaScript).
  let deFrames = 0;
  // One GIF frame a source frame: compare by index (an encoder that cannot
  // write 6.67 cs delays still gets its pictures judged). Otherwise frames
  // were merged: lay them on the source's timeline by their delays.
  const byIndex = d.frames.length === c.frames.length;
  c.frames.forEach((src, k) => {
    const at = ((k + 0.5) * 1000) / fps;
    let j = 0;
    if (byIndex) j = k;
    else while (j + 1 < starts.length && starts[j + 1] <= at) j++;
    const shown = d.frames[j].rgba;
    let se = 0;
    for (let i = 0; i < src.length; i += 4) for (let ch = 0; ch < 3; ch++) se += (src[i + ch] - shown[i + ch]) ** 2;
    psnr += se === 0 ? 100 : 10 * Math.log10((255 * 255) / (se / ((src.length / 4) * 3)));
    if (k % 3 !== 0) return;
    deFrames++;
    const [ba, bb] = [blur(src, c.width, c.height), blur(shown, c.width, c.height)];
    let p = 0, q = 0;
    for (let i = 0, j3 = 0; i < src.length; i += 4, j3 += 3) {
      p += de2000(labOf(src[i], src[i + 1], src[i + 2]), labOf(shown[i], shown[i + 1], shown[i + 2]));
      q += de2000(labOf(ba[j3], ba[j3 + 1], ba[j3 + 2]), labOf(bb[j3], bb[j3 + 1], bb[j3 + 2]));
    }
    dePix += p / (src.length / 4);
    deBlur += q / (src.length / 4);
  });
  return { psnr: psnr / c.frames.length, dePix: dePix / deFrames, deBlur: deBlur / deFrames, gifFrames: d.frames.length, durationMs: t };
}

// ---- Encoders ----
const encoders = [];
const fx = existsSync(wasmPath) ? await ImageFx.load(readFileSync(wasmPath)) : null;
if (fx) {
  for (const [label, o] of [["imagefx", {}], ["imagefx q100", { quality: 100 }], ["imagefx blue noise", { dither: "blue-noise" }], ["imagefx per-frame palettes", { palette: "per-frame" }], ["imagefx no dither", { dither: "none" }]]) {
    encoders.push({
      name: label,
      run(c) {
        const gif = fx.createGif(c.width, c.height, o);
        for (const f of c.frames) gif.observe(f);
        const parts = [];
        let time = 0;
        for (const f of c.frames) {
          const next = time + 1000 / fps;
          gif.addFrame(f, { delay: Math.round(next) - Math.round(time) });
          time = next;
          parts.push(gif.take());
        }
        parts.push(gif.finish());
        return Buffer.concat(parts);
      },
    });
  }
} else {
  console.warn(`no ${wasmPath}: build it with scripts/check-wasm.sh imagefx`);
}
const raw = (c) => ["-f", "rawvideo", "-pix_fmt", "rgba", "-s", `${c.width}x${c.height}`, "-r", String(fps), "-i", c.raw];
encoders.push({
  name: "ffmpeg (LimeKit's old command)",
  run(c) {
    const f = join(out, `${c.name}.ffmpeg.gif`);
    execFileSync("ffmpeg", ["-v", "error", "-y", ...raw(c), "-vf", "split[a][b];[a]palettegen[p];[b][p]paletteuse", f]);
    return readFileSync(f);
  },
});
encoders.push({
  name: "ffmpeg tuned",
  run(c) {
    const f = join(out, `${c.name}.ffmpeg-tuned.gif`);
    execFileSync("ffmpeg", ["-v", "error", "-y", ...raw(c), "-vf", "split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle", f]);
    return readFileSync(f);
  },
});
if (has("magick")) {
  encoders.push({
    name: "ImageMagick",
    run(c) {
      const f = join(out, `${c.name}.magick.gif`);
      execFileSync("magick", ["-delay", String(Math.round(100 / fps)), "-size", `${c.width}x${c.height}`, "-depth", "8", `rgba:${c.raw}`, "-loop", "0", "-layers", "optimize", f]);
      return readFileSync(f);
    },
  });
}
if (gifencPath && existsSync(gifencPath)) {
  const { GIFEncoder, quantize, applyPalette } = await import(gifencPath);
  encoders.push({
    name: "gifenc",
    run(c) {
      const all = new Uint8Array(c.frames.length * c.frames[0].length);
      c.frames.forEach((f, k) => all.set(f, k * f.length));
      const palette = quantize(all, 256);
      const enc = GIFEncoder();
      // applyPalette reads the whole ArrayBuffer under a view: give it a copy.
      for (const f of c.frames) enc.writeFrame(applyPalette(new Uint8Array(f), palette), c.width, c.height, { palette, delay: Math.round(1000 / fps) });
      enc.finish();
      return Buffer.from(enc.bytes());
    },
  });
}
if (has("gifski")) {
  encoders.push({
    name: "gifski",
    run(c) {
      const dir = join(out, `${c.name}-png`);
      mkdirSync(dir, { recursive: true });
      execFileSync("ffmpeg", ["-v", "error", "-y", ...raw(c), join(dir, "f%04d.png")]);
      const f = join(out, `${c.name}.gifski.gif`);
      execFileSync("gifski", ["-q", "--fps", String(fps), "--quality", "90", "-o", f, ...c.frames.map((_, k) => join(dir, `f${String(k + 1).padStart(4, "0")}.png`))]);
      return readFileSync(f);
    },
  });
}
if (has("gifsicle")) {
  encoders.push({
    name: "ffmpeg + gifsicle -O3",
    run(c) {
      const src = join(out, `${c.name}.ffmpeg.gif`);
      if (!existsSync(src)) execFileSync("ffmpeg", ["-v", "error", "-y", ...raw(c), "-vf", "split[a][b];[a]palettegen[p];[b][p]paletteuse", src]);
      const f = join(out, `${c.name}.gifsicle.gif`);
      execFileSync("gifsicle", ["-O3", src, "-o", f]);
      return readFileSync(f);
    },
  });
}

// ---- Run ----
const rows = [];
for (const c of clips) {
  for (const e of encoders) {
    const t0 = performance.now();
    const gif = e.run(c);
    const ms = performance.now() - t0;
    writeFileSync(join(out, `${c.name}.${e.name.replace(/\W+/g, "-")}.gif`), gif);
    const q = quality(c, gif);
    rows.push({ clip: c.name, encoder: e.name, kb: gif.length / 1024, ms, ...q });
    console.error(`${c.name} / ${e.name}: ${(gif.length / 1024).toFixed(0)} KB, ${ms.toFixed(0)} ms, PSNR ${q.psnr.toFixed(2)}`);
  }
}
console.log(`\n${clips[0].width}x${clips[0].height}, ${frameCount} frames at ${fps} fps\n`);
console.log("| clip | encoder | size KB | time ms | PSNR dB | ΔE2000 pixel | ΔE2000 blurred | frames | plays ms |");
console.log("|---|---|--:|--:|--:|--:|--:|--:|--:|");
for (const r of rows) {
  console.log(`| ${r.clip} | ${r.encoder} | ${r.kb.toFixed(0)} | ${r.ms.toFixed(0)} | ${r.psnr.toFixed(2)} | ${r.dePix.toFixed(3)} | ${r.deBlur.toFixed(3)} | ${r.gifFrames} | ${r.durationMs} |`);
}
