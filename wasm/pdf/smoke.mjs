// Proves the module in the browser's execution model under node: builds,
// edits, saves, reopens, encrypts and decrypts documents through pdf.js
// (this module's loader), and checks the results and the errors. Both
// builds: the full one (pdf.wasm) and the core (pdf-core.wasm), which must
// do everything but the content methods and refuse those with needs-full.
// Run from the repository root after building for wasm32.
// Usage: node wasm/pdf/smoke.mjs <pdf.wasm> [<pdf-core.wasm>]
import { readFileSync } from "node:fs";
import { PdfModule, PdfError, STANDARD_FONTS, BUILDS, loadPdf, parsePdfDate, pdfDate, permissionBits } from "./pdf.js";

const fullPath = process.argv[2] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_pdf_wasm.wasm", import.meta.url);
const corePath = process.argv[3];
const failures = [];
const check = (condition, what) => { if (!condition) failures.push(what); };
const throwsCode = (f, code, what) => {
  try { f(); failures.push(`${what}: did not throw`); } catch (e) { check(e instanceof PdfError && e.code === code, `${what}: ${e.code} ${e.message}`); }
};
const ascii = (bytes) => Buffer.from(bytes).toString("latin1");
const cargoVersion = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];

// The loader: one module per build, shared; the right file for each.
{
  const read = (name) => readFileSync(name === BUILDS.full ? fullPath : (corePath ?? fullPath));
  const [f1, f2] = await Promise.all([loadPdf({ full: true, read }), loadPdf({ full: true, read })]);
  check(f1 === f2 && f1.full, "loadPdf({ full: true }) loads the full build once");
  if (corePath) {
    const c = await loadPdf({ read });
    check(c !== f1 && !c.full && c === await loadPdf({ read }), "loadPdf() loads the core build once");
    const doc = c.create();
    doc.addPage();
    const other = f1.create();
    throwsCode(() => other.copyPages(doc, [0]), "bad-handle", "copyPages across modules");
    const carried = f1.open(doc.save());
    check(carried.pageText(0).count === 0, "a core document carried over to the full build");
    for (const d of [doc, other, carried]) d.close();
  }
}

for (const [path, label] of [[fullPath, "pdf.wasm"], ...(corePath ? [[corePath, "pdf-core.wasm"]] : [])]) {
  const pdf = await PdfModule.load(readFileSync(path));
  const before = failures.length;
  await smoke(pdf, label);
  if (failures.length > before) failures.splice(before, 0, `${label}:`);
  else console.log(`${label} ${pdf.version}: smoke test passed`);
}
if (failures.length) {
  console.error(`smoke test failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}

async function smoke(pdf, label) {
  check(pdf.version === cargoVersion, `version ${pdf.version} vs Cargo.toml ${cargoVersion}`);
  check(pdf.full === (label === "pdf.wasm"), `${label}: full is ${pdf.full}`);
  check(STANDARD_FONTS.length === 14, "fourteen standard fonts");

  // A document made here: three pages, one rotated, one cropped.
  const a = pdf.create();
  check(a.addPage([100, 200]) === 0 && a.addPage([110, 210]) === 1 && a.addPage([120, 220]) === 2, "addPage indexes");
  a.setRotation(1, 450);
  a.setCropBox(2, 10, 20, 50, 60);
  check(a.page(1).rotation === 90, `rotation normalised: ${a.page(1).rotation}`);
  check(JSON.stringify(a.page(2).cropBox) === JSON.stringify({ x: 10, y: 20, width: 50, height: 60 }), "crop box");
  const helv = a.embedStandardFont("Helvetica");
  check(Math.abs(helv.widthOfTextAtSize("Hello", 10) - 22.78) < 1e-9, `Helvetica width ${helv.widthOfTextAtSize("Hello", 10)}`);
  check(Math.abs(helv.heightAtSize(10, { descender: false }) - 7.18) < 1e-9, "Helvetica ascent");
  a.drawText(0, "Hello Lime", { x: 10, y: 100, size: 12, font: helv, color: [0.2, 0.4, 0.6], opacity: 0.5, rotate: 30 });
  a.drawRectangle(0, { x: 5, y: 5, width: 50, height: 20, color: [1, 1, 0], opacity: 0.4, blendMode: "Multiply" });
  a.drawEllipse(0, { x: 50, y: 50, xScale: 20, yScale: 10, borderColor: [1, 0, 0], borderWidth: 2 });
  a.drawSvgPath(0, "M0 0L100 40Q50 80 0 0Z", { x: 10, y: 190, scale: 0.5, borderColor: [0, 0, 1], borderWidth: 3, borderLineCap: "round" });
  a.drawLine(0, { start: { x: 0, y: 0 }, end: { x: 100, y: 200 }, thickness: 1 });
  // A 1x1 PNG with alpha and a 1x1 JPEG.
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==", "base64");
  const jpg = Buffer.from("/9j/4AAQSkZJRgABAQEASABIAAD/2wBDAAMCAgICAgMCAgIDAwMDBAYEBAQEBAgGBgUGCQgKCgkICQkKDA8MCgsOCwkJDRENDg8QEBEQCgwSExIQEw8QEBD/yQALCAABAAEBAREA/8wABgAQEAX/2gAIAQEAAD8A0s8g/9k=", "base64");
  const img = a.embedImage(png);
  check(img.width === 1 && img.height === 1, "png size");
  a.drawImage(0, img, { x: 20, y: 20, width: 30, height: 30, rotate: 90, opacity: 0.8 });
  const jimg = a.embedJpg(jpg);
  a.drawImage(1, jimg, { x: 0, y: 0, width: 10, height: 10 });
  a.setInfo("Title", "Smoke ✓ test");
  a.setInfo("Author", "limetools");
  a.setInfo("CreationDate", new Date(Date.UTC(2026, 11, 10, 12, 0, 0)));
  a.setXmp("<x:xmpmeta xmlns:x='adobe:ns:meta/'/>");
  const saved = a.save();
  check(ascii(saved.subarray(0, 8)) === "%PDF-1.7", "header");
  check(ascii(saved.subarray(saved.length - 6)) === "%%EOF\n", "trailer");
  check(ascii(a.save()) === ascii(saved), "deterministic output");

  const back = pdf.open(saved);
  check(back.pageCount === 3, "reopened page count");
  check(back.page(1).rotation === 90 && back.page(2).cropBox.x === 10, "reopened geometry");
  const info = back.getInfo();
  check(info.Title === "Smoke ✓ test" && info.Author === "limetools", `info ${JSON.stringify(info)}`);
  check(parsePdfDate(info.CreationDate)?.getTime() === Date.UTC(2026, 11, 10, 12, 0, 0), `date ${info.CreationDate}`);
  check(pdfDate(new Date(Date.UTC(2026, 0, 2, 3, 4, 5))) === "D:20260102030405Z", "pdfDate");
  check(back.hasXmp && back.getXmp().includes("xmpmeta"), "xmp");
  back.setXmp(null);
  back.setInfo("Author", null);
  const stripped = pdf.open(back.save());
  check(!stripped.hasXmp && stripped.getInfo().Author === undefined && stripped.getInfo().Title, "strip xmp and one key");
  stripped.removeInfo();
  check(Object.keys(pdf.open(stripped.save()).getInfo()).length === 0, "remove info");

  // Copy pages across documents (and within one), reorder, delete.
  const merged = pdf.create();
  check(JSON.stringify(merged.copyPages(back, [2, 0])) === "[0,1]", "copyPages indexes");
  merged.copyPages(back, [1], 1);
  check(merged.pages().map((p) => p.mediaBox.width).join() === "120,110,100", "copy order");
  merged.copyPages(merged, [0]);
  check(merged.pageCount === 4, "duplicate via copyPages");
  merged.removePage(3);
  merged.movePage(2, 0);
  check(merged.pages().map((p) => p.mediaBox.width).join() === "100,120,110", "move");
  merged.reorder([2, 2, 0]);
  check(merged.pages().map((p) => p.mediaBox.width).join() === "110,110,100", "reorder with a repeat");
  const mergedBytes = merged.save({ objectStreams: false });
  check(ascii(mergedBytes).includes("\nxref\n"), "classic xref table");
  check(pdf.open(mergedBytes).pageCount === 3, "merged reopens");

  // Encryption: AES-256 with user and owner passwords.
  const locked = merged.save({ encrypt: { userPassword: "user pw", ownerPassword: "owner pw", permissions: { print: false } } });
  throwsCode(() => pdf.open(locked), "password", "no password");
  throwsCode(() => pdf.open(locked, { password: "nope" }), "password", "wrong password");
  const asUser = pdf.open(locked, { password: "user pw" });
  check(asUser.encrypted && asUser.security.method === "aes-256" && asUser.security.revision === 6 && !asUser.security.owner, `security ${JSON.stringify(asUser.security)}`);
  check(asUser.security.permissions.print === false && asUser.security.permissions.copy === true, "permissions");
  const asOwner = pdf.open(locked, { password: "owner pw" });
  check(asOwner.security.owner && asOwner.pageCount === 3, "owner password");
  const unlocked = pdf.open(asUser.save());
  check(!unlocked.encrypted && unlocked.pageCount === 3, "unlock");
  check(permissionBits({}) === -4, "all permissions is -4");

  // A blob streams in.
  const fromBlob = await pdf.openBlob(new Blob([saved]));
  check(fromBlob.pageCount === 3, "openBlob");

  // An embedded TrueType font, when one is on this machine.
  for (const path of ["/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf", "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"]) {
    let bytes;
    try { bytes = readFileSync(path); } catch { continue; }
    const doc = pdf.create();
    doc.addPage([300, 100]);
    const font = doc.embedFont(bytes);
    check(font.widthOfTextAtSize("Ωmega ✓", 12) > 20, "embedded font width");
    doc.drawText(0, "Ωmega ✓ Ünïcödé", { x: 10, y: 50, size: 12, font });
    const out = doc.save();
    check(ascii(out).includes("/FontFile2") || out.length > 1000, "font embedded");
    check(pdf.open(out).pageCount === 1, "embedded font document reopens");
    break;
}

  // Text with positions, search, true redaction, scrubbing.
  if (!pdf.full) {
    const doc = pdf.create();
    doc.addPage();
    throwsCode(() => doc.pageText(0), "needs-full", "pageText on the core");
    throwsCode(() => doc.findText(0, "x"), "needs-full", "findText on the core");
    throwsCode(() => doc.redactPage(0, []), "needs-full", "redactPage on the core");
    throwsCode(() => doc.scrubText(["x"]), "needs-full", "scrubText on the core");
    throwsCode(() => doc.compress(), "needs-full", "compress on the core");
    check(typeof pdf.exports.page_text === "undefined" && typeof pdf.exports.compress === "undefined", "the core has no content exports");
    doc.close();
  } else {
    const doc = pdf.create();
    doc.addPage([400, 300]);
    const f = doc.embedStandardFont("Helvetica");
    doc.drawText(0, "Name: John Smith, born 1970", { x: 20, y: 200, size: 12, font: f });
    doc.drawText(0, "Second line", { x: 20, y: 150, size: 12, font: f });
    doc.setInfo("Author", "John Smith");
    const src = pdf.open(doc.save());
    const t = src.pageText(0);
    check(t.text === "Name: John Smith, born 1970\nSecond line", `pageText ${JSON.stringify(t.text)}`);
    check(t.count === 38 && Math.abs(t.quads[0] - 20) < 0.01, `glyph quads ${t.count} ${t.quads[0]}`);
    const hits = src.findText(0, "johnsmith");
    check(hits.length === 1 && hits[0].glyphs.length === 9 && hits[0].boxes.length === 1, `findText ${JSON.stringify(hits)}`);
    const report = src.redactPage(0, hits[0].boxes);
    check(report.glyphs === 10 && report.flatten === null, `redactPage ${JSON.stringify(report)}`);
    check(src.scrubText(["John Smith"]) === 1, "scrubText");
    const red = pdf.open(src.save());
    const after = red.pageText(0).text;
    check(!/john|smith/i.test(after) && after.startsWith("Name:") && after.includes("born 1970"), `after redaction ${JSON.stringify(after)}`);
    check(!/smith/i.test(ascii(red.save({ compress: false }))), "no trace in the bytes");
    check(red.getInfo().Author === "", `author scrubbed: ${JSON.stringify(red.getInfo())}`);
    const vt = red.viewTransform(0, 90);
    check(vt.width === 300 && vt.height === 400 && vt.matrix.join() === "0,1,1,0,0,0", `viewTransform ${JSON.stringify(vt)}`);
    for (const d of [doc, src, red]) d.close();
}

  // Compression: a photographic PNG drawn small becomes a smaller JPEG.
  if (pdf.full) {
    const { deflateSync } = await import("node:zlib");
    const w = 1200, h = 1000;
    const raw = Buffer.alloc((w * 3 + 1) * h);
    let seed = 7;
    for (let y = 0; y < h; y++) {
      raw[y * (w * 3 + 1)] = 0;
      for (let x = 0; x < w * 3; x++) {
        seed = (seed * 1103515245 + 12345) & 0x7fffffff;
        raw[y * (w * 3 + 1) + 1 + x] = ((x + y) & 255) ^ (seed >> 27);
      }
    }
    const crc = (buf) => { let c, table = []; for (let n = 0; n < 256; n++) { c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; table[n] = c >>> 0; } let r = -1; for (const b of buf) r = table[(r ^ b) & 255] ^ (r >>> 8); return (r ^ -1) >>> 0; };
    const chunk = (type, data) => { const len = Buffer.alloc(4); len.writeUInt32BE(data.length); const td = Buffer.concat([Buffer.from(type), data]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([len, td, c]); };
    const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
    const pngBytes = Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
    const doc = pdf.create();
    doc.addPage([612, 792]);
    doc.drawImage(0, doc.embedPng(pngBytes), { x: 72, y: 72, width: 300, height: 250 });
    const before = doc.save();
    const big = pdf.open(before);
    const full = big.compress({ jpegQuality: 70 });
    check(full.imagesToJpeg === 1 && full.imagesResampled === 0, `full-size JPEG ${JSON.stringify(full)}`);
    const strong = pdf.open(before);
    const r = strong.compress("strong");
    const after = strong.save();
    check(r.imagesResampled === 1 && r.imagesToJpeg === 1 && after.length < before.length / 4, `compress strong ${JSON.stringify(r)} ${before.length} -> ${after.length}`);
    check(pdf.open(after).pageCount === 1, "compressed reopens");
    const lossless = pdf.open(before);
    lossless.compress("lossless");
    check(lossless.save().length <= before.length, "lossless never grows");
    for (const d of [doc, big, strong, lossless]) d.close();
}

  // Errors.
  throwsCode(() => pdf.open(new Uint8Array([1, 2, 3])), "not-pdf", "not a PDF");
  throwsCode(() => a.setRotation(9, 90), "no-page", "page out of range");
  throwsCode(() => a.embedImage(new Uint8Array([1, 2, 3])), "image", "bad image");
  throwsCode(() => a.embedFont(new Uint8Array([0, 1, 0, 0])), "font", "bad font");
  a.close();
  throwsCode(() => a.pageCount, "bad-handle", "closed document");

  // Speed: a 300-page document, drawn on, saved, reopened, merged.
  const big = pdf.create();
  const font = big.embedStandardFont("Times-Roman");
  let t = performance.now();
  for (let i = 0; i < 300; i++) {
    big.addPage([612, 792]);
    big.drawText(i, `Page ${i + 1}`, { x: 72, y: 720, size: 24, font });
}
  const bigBytes = big.save();
  const built = performance.now() - t;
  t = performance.now();
  const bigBack = pdf.open(bigBytes);
  const again = bigBack.save();
  const roundTrip = performance.now() - t;
  check(pdf.open(again).pageCount === 300, "300 pages round trip");
  console.log(`${label}, 300 pages: built and saved in ${built.toFixed(1)} ms (${bigBytes.length} bytes); opened and saved again in ${roundTrip.toFixed(1)} ms`);

  for (const d of [back, stripped, merged, asUser, asOwner, unlocked, fromBlob, big, bigBack]) d.close();
}
