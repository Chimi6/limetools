// Proves the module in the browser's execution model under node: loads it,
// decodes the photo-like fixtures as RGBA and as gray, checks results,
// options, errors, and the speed of a 1280x720 frame; then the encoder
// builds (smoke-encode.mjs), read back by the decoder.
// Usage (wasm/barcode/build.sh runs it): node wasm/barcode/smoke.mjs
//   barcode.wasm barcode-encode-qr.wasm barcode-encode-1d.wasm
import { readFileSync } from "node:fs";
import { BarcodeReader, FORMATS } from "./barcode.js";
import { readPgm, toRgba } from "./pgm.mjs";
import { smokeEncode } from "./smoke-encode.mjs";

const built = (name) => new URL(`../../target/barcode/${name}`, import.meta.url);
const [wasmPath, qrPath, oneDPath] = [2, 3, 4].map((i, k) => process.argv[i] ?? built(["barcode.wasm", "barcode-encode-qr.wasm", "barcode-encode-1d.wasm"][k]));
const reader = await BarcodeReader.load(readFileSync(wasmPath));
const failures = [];
const check = (condition, what) => { if (!condition) failures.push(what); };

const cargoVersion = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];
check(reader.version === cargoVersion, `version ${reader.version} vs Cargo.toml ${cargoVersion}`);
check(FORMATS.length === 9 && FORMATS[8] === "qr_code", "nine formats, QR last");

const dir = new URL("../../crates/barcode/tests/fixtures/", import.meta.url);
const expected = {};
for (const line of readFileSync(new URL("expected.tsv", dir), "utf8").split("\n")) {
  if (!line || line.startsWith("#")) continue;
  // QR lines carry the bytes in hex fourth; the text is what is shown.
  const [file, format, text] = line.split("\t");
  (expected[file] ??= []).push(...(format ? [`${format}:${text}`] : []));
}
for (const [file, want] of Object.entries(expected)) {
  const { width, height, gray } = readPgm(new Uint8Array(readFileSync(new URL(file, dir))));
  const rgba = toRgba(gray);
  const got = reader.decode(rgba, width, height).map((r) => `${r.format}:${r.text}`).sort();
  check(JSON.stringify(got) === JSON.stringify([...want].sort()), `${file}: ${got} (want ${want})`);
  // ImageData-shaped input and the gray path agree.
  const viaImageData = reader.decode({ data: rgba, width, height }).map((r) => `${r.format}:${r.text}`).sort();
  check(JSON.stringify(viaImageData) === JSON.stringify(got), `${file}: ImageData form`);
  const viaGray = reader.decode(gray, width, height, { gray: true }).map((r) => `${r.format}:${r.text}`).sort();
  check(JSON.stringify(viaGray) === JSON.stringify(got), `${file}: gray form`);
}

// The shape of one result, BarcodeDetector names included.
{
  const { width, height, gray } = readPgm(new Uint8Array(readFileSync(new URL("ean13-tilted.pgm", dir))));
  const [r] = reader.decode(toRgba(gray), width, height);
  check(r && r.rawValue === "4006381333931" && r.text === r.rawValue, "ean13 rawValue");
  check(r && r.cornerPoints.length === 4 && r.boundingBox.width > 100 && r.boundingBox.height > 10, `geometry ${JSON.stringify(r?.boundingBox)}`);
  check(r && r.bytes instanceof Uint8Array && r.bytes.length === 13 && r.lines >= 2 && r.gs1 === false, "bytes, lines, gs1");
  // Formats filter.
  check(reader.decode(toRgba(gray), width, height, { formats: ["code_128"] }).length === 0, "formats filter excludes");
  check(reader.decode(toRgba(gray), width, height, { formats: ["ean_13"] }).length === 1, "formats filter includes");
  // The frame buffer path.
  reader.frame(width, height).set(toRgba(gray));
  check(reader.decodeFrame(width, height).length === 1, "frame + decodeFrame");
  // Errors.
  let threw = false;
  try { reader.decode(toRgba(gray), width, height, { formats: ["pdf417"] }); } catch { threw = true; }
  check(threw, "unknown format throws");
  threw = false;
  try { reader.decode(new Uint8Array(10), width, height); } catch { threw = true; }
  check(threw, "wrong buffer size throws");
}

// QR: the details, text decoded by character set, mirrored and inverted
// symbols, and QR alone or 1D alone by the formats option.
{
  const load = (f) => {
    const { width, height, gray } = readPgm(new Uint8Array(readFileSync(new URL(f, dir))));
    return { width, height, rgba: toRgba(gray) };
  };
  const kanji = load("qr-kanji-eci.pgm");
  const [k] = reader.decode(kanji.rgba, kanji.width, kanji.height);
  check(k && k.format === "qr_code" && k.rawValue === "点数 Grüße", `kanji + ECI text ${k?.rawValue}`);
  check(k && k.qr && k.qr.version >= 1 && "LMQH".includes(k.qr.ecLevel) && k.qr.sequence === null, `qr details ${JSON.stringify(k?.qr)}`);
  check(k && k.bytes.length === 12 && k.cornerPoints.length === 4, "qr bytes and corners");
  const mirrored = load("qr-mirrored.pgm");
  check(reader.decode(mirrored.rgba, mirrored.width, mirrored.height)[0]?.qr?.mirrored === true, "mirrored flag");
  const inverted = load("qr-inverted.pgm");
  check(reader.decode(inverted.rgba, inverted.width, inverted.height)[0]?.qr?.inverted === true, "inverted flag");
  const mixed = load("qr-two-and-ean.pgm");
  const only = (formats) => reader.decode(mixed.rgba, mixed.width, mixed.height, { formats }).map((r) => r.format).sort().join();
  check(only(["qr_code"]) === "qr_code,qr_code", `QR only: ${only(["qr_code"])}`);
  check(only(["ean_13"]) === "ean_13", `EAN only: ${only(["ean_13"])}`);
}

// Hostile sizes: tiny, a single row, one column, and zero-filled.
for (const [w, h] of [[1, 1], [8, 1], [1, 400], [300, 2], [64, 64]]) {
  check(reader.decode(new Uint8Array(w * h * 4), w, h).length === 0, `empty ${w}x${h}`);
}

// Speed: a 1280x720 frame of clutter, live-camera settings (1D and QR).
// The budget is generous for CI machines; bench.mjs has the real numbers.
{
  const { width, height, gray } = readPgm(new Uint8Array(readFileSync(new URL("none-clutter.pgm", dir))));
  const big = new Uint8Array(1280 * 720);
  for (let y = 0; y < 720; y++) for (let x = 0; x < 1280; x++) big[y * 1280 + x] = gray[(y % height) * width + (x % width)];
  const rgba = toRgba(big);
  reader.decode(rgba, 1280, 720);
  const t = performance.now();
  for (let k = 0; k < 5; k++) reader.decode(rgba, 1280, 720);
  const ms = (performance.now() - t) / 5;
  console.log(`1280x720 frame: ${ms.toFixed(1)} ms`);
  check(ms < 60, `1280x720 frame took ${ms.toFixed(1)} ms`);
}

failures.push(...(await smokeEncode(readFileSync(wasmPath), readFileSync(qrPath), readFileSync(oneDPath))));

if (failures.length) {
  console.error(`smoke test failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log(`smoke test passed (${Object.keys(expected).length} fixtures, the encoders read back)`);
