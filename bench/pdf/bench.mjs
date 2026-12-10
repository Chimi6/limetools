// The pdf module against pdf-lib 1.17.1 under node (test-time only).
//   (cd bench/pdf && npm install)
//   node bench/pdf/bench.mjs [pdf.wasm] [files...]
// Without files: Sublime's bench PDFs when a Sublime checkout sits beside
// this repository (../Sublime/bench/data), else documents made here.
import { readFileSync, existsSync, readdirSync } from "node:fs";
import { basename } from "node:path";
import { brotliCompressSync, gzipSync } from "node:zlib";
import * as lib from "pdf-lib";
import { PdfModule } from "../../wasm/pdf/pdf.js";
import { runSuite } from "./suite.mjs";

const args = process.argv.slice(2);
const wasmPath = args[0]?.endsWith(".wasm") ? args.shift() : new URL("../../target/wasm32-unknown-unknown/release/limetools_pdf_wasm.wasm", import.meta.url);
const wasm = readFileSync(wasmPath);
const pdf = await PdfModule.load(wasm);
let paths = args;
const sublime = new URL("../../../Sublime/bench/data/", import.meta.url);
if (!paths.length && existsSync(sublime)) {
  paths = readdirSync(sublime).filter((n) => /^(xbase14|xgs|xstory|estock|dphoto)\.pdf$/.test(n)).map((n) => new URL(n, sublime).pathname);
}
const files = Object.fromEntries(paths.map((p) => [basename(p), new Uint8Array(readFileSync(p))]));
console.log(`node ${process.version}, pdf ${pdf.version}`);
const rows = await runSuite({ files, lib, pdf, runs: Number(process.env.RUNS ?? 5) });
const libPath = new URL("./node_modules/pdf-lib/dist/pdf-lib.min.js", import.meta.url);
const size = (b) => `${b.length} B, ${gzipSync(b, { level: 9 }).length} gz, ${brotliCompressSync(b).length} br`;
console.log(`pdf.wasm + pdf.js: ${size(Buffer.concat([wasm, readFileSync(new URL("../../wasm/pdf/pdf.js", import.meta.url))]))}`);
if (existsSync(libPath)) console.log(`pdf-lib.min.js: ${size(readFileSync(libPath))}`);
console.log(JSON.stringify(rows));
