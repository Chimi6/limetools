// Proves the module in the browser's execution model under node: builds,
// edits, saves, reopens, encrypts and decrypts documents through pdf.js
// (this module's loader), and checks the results and the errors.
// Run from the repository root after building for wasm32.
import { readFileSync } from "node:fs";
import { PdfModule, PdfError, STANDARD_FONTS, parsePdfDate, pdfDate, permissionBits } from "./pdf.js";

const wasmPath = process.argv[2] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_pdf_wasm.wasm", import.meta.url);
const pdf = await PdfModule.load(readFileSync(wasmPath));
const failures = [];
const check = (condition, what) => { if (!condition) failures.push(what); };
const throwsCode = (f, code, what) => {
  try { f(); failures.push(`${what}: did not throw`); } catch (e) { check(e instanceof PdfError && e.code === code, `${what}: ${e.code} ${e.message}`); }
};
const ascii = (bytes) => Buffer.from(bytes).toString("latin1");

const cargoVersion = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];
check(pdf.version === cargoVersion, `version ${pdf.version} vs Cargo.toml ${cargoVersion}`);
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
console.log(`300 pages: built and saved in ${built.toFixed(1)} ms (${bigBytes.length} bytes); opened and saved again in ${roundTrip.toFixed(1)} ms`);

for (const d of [back, stripped, merged, asUser, asOwner, unlocked, fromBlob, big, bigBack]) d.close();
if (failures.length) {
  console.error(`smoke test failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log(`pdf ${pdf.version}: smoke test passed`);
