// The barcode module's QR encoder against qrcode-generator 2.0.4 (the
// encoder qr-code-styling bundles) and Nayuki's QR Code generator (npm
// build 1.8.0) under node; test-time only, never shipped.
//   (cd bench/encode && npm install)
//   wasm/barcode/build.sh   (or scripts/check-wasm.sh barcode)
//   node bench/encode/bench.mjs [target/barcode/barcode-encode-qr.wasm]
// Prints, per input: the version each chose and the time to make the
// module matrix (median of rounds of at least 200 ms each); then each
// library's download size, minified, gzip -9 and brotli.
import { readFileSync } from "node:fs";
import { brotliCompressSync, gzipSync } from "node:zlib";
import * as esbuild from "esbuild";
import qrcodegen from "nayuki-qr-code-generator";
import qrcode from "qrcode-generator";
import { BarcodeWriter } from "../../wasm/barcode/barcode-encode.js";

const wasmPath = process.argv[2] ?? new URL("../../target/barcode/barcode-encode-qr.wasm", import.meta.url);
const wasm = readFileSync(wasmPath);
const writer = await BarcodeWriter.load(wasm);
// Every input below is ASCII, so qrcode-generator's default byte conversion
// (char code & 0xff) writes the same bytes as UTF-8.

const ascii = (n, seed = 1) => {
  let s = "";
  let x = seed;
  while (s.length < n) {
    x = (x * 1103515245 + 12345) >>> 0;
    s += String.fromCharCode(32 + ((x >>> 16) % 95));
  }
  return s;
};
const cases = [
  ["URL", "https://limekit.net/tools/qr/qr-generator", "M"],
  ["Wi-Fi", "WIFI:T:WPA;S:MyHomeWiFi;P:correct horse battery staple;;", "Q"],
  ["vCard", "BEGIN:VCARD\nVERSION:3.0\nN:Doe;Jane;;;\nFN:Jane Doe\nORG:Lime Kit\nTITLE:Engineer\nTEL;TYPE=CELL:+15550102000\nEMAIL:jane@example.com\nURL:https://limekit.net\nADR;TYPE=WORK:;;1 Main St;Springfield;IL;62701;USA\nEND:VCARD", "M"],
  ["mixed: order + digits", `ORDER 2026-12-10 SKU ${"0123456789".repeat(8)} QTY 12 https://example.com/o/${"9".repeat(30)}`, "M"],
  ["1 KB text", ascii(1000), "L"],
  ["2,900 B (v40-L)", ascii(2900, 7), "L"],
  ["7,000 digits", "31415926535897932384".repeat(350), "L"],
  ["1,250 B at H (v40-H)", ascii(1250, 3), "H"],
];
const nayukiEcc = { L: qrcodegen.QrCode.Ecc.LOW, M: qrcodegen.QrCode.Ecc.MEDIUM, Q: qrcodegen.QrCode.Ecc.QUARTILE, H: qrcodegen.QrCode.Ecc.HIGH };

function time(f) {
  for (let i = 0; i < 5; i++) f();
  const rounds = [];
  for (let r = 0; r < 5; r++) {
    let n = 0;
    const t = performance.now();
    let el = 0;
    while ((el = performance.now() - t) < 200) {
      f();
      n++;
    }
    rounds.push((el / n) * 1000);
  }
  rounds.sort((a, b) => a - b);
  return rounds[2];
}

console.log(`node ${process.version}, barcode ${writer.version} (${wasm.length} B module)\n`);
console.log("| input | version (ours / qrcode-generator / Nayuki) | ours µs | qrcode-generator µs | Nayuki µs | vs qrcode-generator | vs Nayuki |");
console.log("|---|---|--:|--:|--:|--:|--:|");
const rows = [];
for (const [name, text, ec] of cases) {
  const ours = () => writer.qr(text, { ecLevel: ec });
  const qg = () => {
    const q = qrcode(0, ec);
    q.addData(text, /^\d+$/.test(text) ? "Numeric" : "Byte");
    q.make();
    return q;
  };
  const ny = () => qrcodegen.QrCode.encodeSegments(qrcodegen.QrSegment.makeSegments(text), nayukiEcc[ec], 1, 40, -1, false);
  const v = [ours().version, (qg().getModuleCount() - 17) / 4, ny().version];
  const t = [time(ours), time(qg), time(ny)];
  rows.push({ name, versions: v, us: t });
  console.log(`| ${name} | ${v.join(" / ")} | ${t[0].toFixed(0)} | ${t[1].toFixed(0)} | ${t[2].toFixed(0)} | ${(t[1] / t[0]).toFixed(1)}x | ${(t[2] / t[0]).toFixed(1)}x |`);
}

const size = (b) => [b.length, gzipSync(b, { level: 9 }).length, brotliCompressSync(b).length];
const minify = async (path) => Buffer.from((await esbuild.build({ entryPoints: [path], bundle: true, minify: true, format: "esm", write: false, logLevel: "silent" })).outputFiles[0].contents);
const here = (p) => new URL(p, import.meta.url).pathname;
const loader = await minify(here("../../wasm/barcode/barcode-encode.js"));
const sizes = [
  ["barcode-encode-qr.wasm", size(wasm)],
  ["barcode-encode.js (minified)", size(loader)],
  ["the two together", size(Buffer.concat([wasm, loader]))],
  ["qrcode-generator 2.0.4 (minified)", size(await minify(here("node_modules/qrcode-generator/dist/qrcode.mjs")))],
  ["Nayuki 1.8.0 (minified)", size(await minify(here("node_modules/nayuki-qr-code-generator/index.js")))],
  ["qr-code-styling 1.9.2 (its minified bundle)", size(readFileSync(here("node_modules/qr-code-styling/lib/qr-code-styling.js")))],
];
console.log("\n| download | bytes | gzip -9 | brotli |\n|---|--:|--:|--:|");
for (const [name, [raw, gz, br]] of sizes) console.log(`| ${name} | ${raw} | ${gz} | ${br} |`);
console.log(JSON.stringify({ rows, sizes }));
