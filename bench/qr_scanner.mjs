// Test-time driver for qr-scanner (github.com/nimiq/qr-scanner, MIT), the
// JavaScript QR reader LimeKit used before limetools had one, for
// bench/compare.py. Its decoder is a Web Worker (a fork of jsQR); this runs
// that worker's code in node with a stand-in `self`, on PGM (P5) files, and
// prints `file<TAB>hex-of-text-as-UTF-8<TAB>milliseconds` or `file<TAB>-<TAB>ms`.
//
//   node bench/qr_scanner.mjs path/to/qr-scanner-worker.min.js [--invert] FILE...
//
// `--invert` sets the worker's inversion mode to "both" (it reads light-on-
// dark codes too, at about twice the time); LimeKit used the default,
// "original". qr-scanner reads one code per image. Never shipped.
import { readFileSync } from "node:fs";

const [workerPath, ...rest] = process.argv.slice(2);
const invert = rest.includes("--invert");
const files = rest.filter((a) => !a.startsWith("--"));
const source = readFileSync(workerPath, "utf8");
// The worker is a template literal in the file: evaluate it to unescape it.
const code = new Function(`return ${source.slice(source.indexOf("[`") + 1, source.lastIndexOf("`]") + 1)}`)();
let reply;
const self = { postMessage: (m) => { reply = m; }, close() {} };
new Function("self", code)(self);
if (invert) self.onmessage({ data: { id: 0, type: "inversionMode", data: "both" } });

function readPgm(bytes) {
  let i = 0;
  const fields = [];
  while (fields.length < 4) {
    while (/\s/.test(String.fromCharCode(bytes[i]))) i++;
    if (bytes[i] === 0x23) { while (bytes[i] !== 0x0a) i++; continue; }
    const start = i;
    while (!/\s/.test(String.fromCharCode(bytes[i]))) i++;
    fields.push(new TextDecoder().decode(bytes.subarray(start, i)));
  }
  const width = Number(fields[1]);
  const height = Number(fields[2]);
  return { width, height, gray: bytes.subarray(i + 1, i + 1 + width * height) };
}

for (const file of files) {
  const { width, height, gray } = readPgm(new Uint8Array(readFileSync(file)));
  const rgba = new Uint8ClampedArray(width * height * 4);
  for (let k = 0; k < gray.length; k++) {
    rgba[4 * k] = rgba[4 * k + 1] = rgba[4 * k + 2] = gray[k];
    rgba[4 * k + 3] = 255;
  }
  const t = performance.now();
  reply = null;
  self.onmessage({ data: { id: 1, type: "decode", data: { data: rgba, width, height } } });
  const ms = performance.now() - t;
  const text = reply?.data;
  const hex = text == null ? "-" : Buffer.from(text, "utf8").toString("hex");
  console.log(`${file}\t${hex}\t${ms.toFixed(3)}`);
}
