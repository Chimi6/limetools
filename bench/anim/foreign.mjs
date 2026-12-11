// Decodes the files foreign.py wrote with imagefx and compares every frame
// with what Pillow decoded (fully transparent pixels compare equal whatever
// their colour bytes; frames merged or split by delay compare by timeline).
//   node bench/anim/foreign.mjs out-dir [wasm]
import { readFileSync } from "node:fs";
import path from "node:path";
import { ImageFx } from "../../wasm/imagefx/imagefx.js";

const dir = process.argv[2];
const fx = await ImageFx.load(readFileSync(process.argv[3] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_imagefx_wasm.wasm", import.meta.url)));
const cases = JSON.parse(readFileSync(path.join(dir, "cases.json"), "utf8"));
const norm = (f) => {
  const o = Uint8Array.from(f);
  for (let i = 0; i < o.length; i += 4) if (o[i + 3] === 0) o.fill(0, i, i + 4);
  return o.join(",");
};
const timeline = (fs, ds) => fs.flatMap((f, i) => Array(Math.max(1, Math.round(ds[i] / 10))).fill(f));
let failed = 0;
for (const c of cases) {
  const raw = readFileSync(path.join(dir, `${c.name}.rgba`));
  const size = c.width * c.height * 4;
  const want = Array.from({ length: c.frames }, (_, i) => norm(raw.subarray(i * size, (i + 1) * size)));
  const d = fx.decode(readFileSync(path.join(dir, c.name)));
  const got = d.frames.map((f) => norm(f.rgba));
  let ok;
  if (c.frames === 1 || got.length === 1) ok = got.length === c.frames && got[0] === want[0];
  else ok = timeline(got, d.frames.map((f) => f.delay)).join("|") === timeline(want, c.delays).join("|");
  let note = "";
  if (!ok) {
    const n = Math.min(got.length, want.length);
    for (let k = 0; k < n; k++) {
      if (got[k] !== want[k]) {
        const a = got[k].split(","), b = want[k].split(",");
        const i = a.findIndex((v, j) => v !== b[j]);
        note = ` frame ${k} byte ${i}: ours ${a.slice(i - (i % 4), i - (i % 4) + 4)} Pillow ${b.slice(i - (i % 4), i - (i % 4) + 4)}`;
        break;
      }
    }
    if (got.length !== want.length) note += ` (${got.length} vs ${want.length} frames)`;
  }
  console.log(`${ok ? "ok  " : "FAIL"} ${c.name}${note}`);
  failed += !ok;
}
console.log(`${cases.length - failed}/${cases.length} agree with Pillow`);
process.exit(failed ? 1 : 0);
