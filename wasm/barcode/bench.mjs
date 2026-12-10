// Times the module on 1280x720 frames written by the `speed` example:
//   cargo run --release -p limetools-barcode --features testkit --example speed -- --write DIR
//   node wasm/barcode/bench.mjs DIR [barcode.wasm]
import { readFileSync, readdirSync } from "node:fs";
import { BarcodeReader } from "./barcode.js";
import { readPgm, toRgba } from "./pgm.mjs";

const dir = process.argv[2];
const wasmPath = process.argv[3] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_barcode_wasm.wasm", import.meta.url);
const reader = await BarcodeReader.load(readFileSync(wasmPath));
const files = readdirSync(dir).filter((f) => f.endsWith(".pgm")).sort();
const groups = {};
for (const f of files) (groups[f.replace(/-\d+\.pgm$/, "")] ??= []).push(f);
console.log("| frame (1280x720) | options | mean ms | worst ms | codes read |");
console.log("|---|---|--:|--:|--:|");
for (const [name, list] of Object.entries(groups)) {
  const frames = list.map((f) => {
    const { width, height, gray } = readPgm(new Uint8Array(readFileSync(`${dir}/${f}`)));
    return { width, height, rgba: toRgba(gray) };
  });
  for (const tryHarder of [false, true]) {
    let total = 0, worst = 0, read = 0;
    for (const { width, height, rgba } of frames) {
      reader.decode(rgba, width, height, { tryHarder }); // warm
      let best = Infinity;
      let found;
      for (let k = 0; k < 3; k++) {
        const t = performance.now();
        found = reader.decode(rgba, width, height, { tryHarder });
        best = Math.min(best, performance.now() - t);
      }
      read += found.length;
      total += best;
      worst = Math.max(worst, best);
    }
    console.log(`| ${name.replace(/-/g, " ")} | ${tryHarder ? "try_harder" : "default"} | ${(total / frames.length).toFixed(2)} | ${worst.toFixed(2)} | ${read} |`);
  }
}
