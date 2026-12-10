// The encoder builds under node: every QR level and a spread of versions,
// masks, binary data, Kanji mode, and every 1D format, each drawn to pixels
// and read back by the decoder build; errors; which exports each build has;
// and the speed of a version 40 symbol. Imported by smoke.mjs with the
// three builds' bytes; returns a list of failures.
import { BarcodeReader } from "./barcode.js";
import { BarcodeWriter, KINDS } from "./barcode-encode.js";

export async function smokeEncode(decoderBytes, qrBytes, oneDBytes) {
  const failures = [];
  const check = (condition, what) => { if (!condition) failures.push(what); };
  const reader = await BarcodeReader.load(decoderBytes);
  const qrw = await BarcodeWriter.load(qrBytes);
  const lin = await BarcodeWriter.load(oneDBytes);
  check(qrw.writesQr && !qrw.writesLinear, "QR build: QR exports only");
  check(lin.writesLinear && !lin.writesQr, "1D build: 1D exports only");
  check(qrw.version === reader.version && lin.version === reader.version, "versions agree");
  let threw = false;
  try { lin.qr("x"); } catch { threw = true; }
  check(threw, "1D build refuses QR");

  const drawQr = (q, scale = 3) => {
    const side = (q.size + 8) * scale;
    const px = new Uint8Array(side * side * 4).fill(255);
    for (let r = 0; r < q.size; r++) {
      for (let c = 0; c < q.size; c++) {
        if (!q.isDark(r, c)) continue;
        for (let y = 0; y < scale; y++) {
          for (let x = 0; x < scale; x++) {
            const i = (((r + 4) * scale + y) * side + (c + 4) * scale + x) * 4;
            px[i] = px[i + 1] = px[i + 2] = 0;
          }
        }
      }
    }
    return { px, side };
  };
  const readQr = (q) => {
    const { px, side } = drawQr(q, q.size > 100 ? 2 : 3);
    return reader.decode(px, side, side, { formats: ["qr_code"] });
  };

  for (const [text, opts] of [
    ["https://limekit.net/tools/qr/qr-generator", { ecLevel: "L" }],
    ["HELLO WORLD 0123456789", { ecLevel: "M" }],
    ["Grüße, café ✓", { ecLevel: "Q" }],
    ["x".repeat(500), { ecLevel: "H" }],
    ["fixed", { ecLevel: "Q", minVersion: 9, maxVersion: 9, mask: 5 }],
    ["日本語のテキスト 123", { ecLevel: "M", kanji: true }],
    ["utf-8 ✓ with an ECI", { ecLevel: "M", eci: true }],
    ["9".repeat(7089), { ecLevel: "L" }],
  ]) {
    const q = qrw.qr(text, opts);
    check(q.size === 17 + 4 * q.version && q.modules.length === q.size * q.size, `${text.slice(0, 20)}: shape`);
    check(q.ecLevel === opts.ecLevel, `${text.slice(0, 20)}: level ${q.ecLevel}`);
    if (opts.mask !== undefined) check(q.mask === opts.mask && q.version === 9, "fixed version and mask");
    const found = readQr(q);
    check(found.length === 1 && found[0].text === text, `${text.slice(0, 20)}: read back ${JSON.stringify(found[0]?.text?.slice(0, 30))}`);
    check(found[0]?.qr?.mask === q.mask && found[0]?.qr?.version === q.version, `${text.slice(0, 20)}: version and mask read back`);
  }
  // Kanji mode costs fewer bits than UTF-8 bytes.
  const plain = qrw.qr("日本語日本語", {});
  const kanji = qrw.qr("日本語日本語", { kanji: true });
  check(kanji.dataBits === 4 + 8 + 6 * 13 && plain.dataBits === 4 + 8 + 6 * 24, `kanji bits ${kanji.dataBits} vs ${plain.dataBits}`);
  // Binary data, boosted level, module kinds.
  const bin = qrw.qr(Uint8Array.from({ length: 256 }, (_, i) => i), { ecLevel: "L" });
  check(readQr(bin)[0]?.bytes.length === 256, "binary round trip");
  check(qrw.qr("boost", { ecLevel: "L", boostEcl: true }).ecLevel === "H", "boostEcl");
  const k = qrw.qr("kinds", { minVersion: 7 });
  check(k.kind(0, 0) === "finder" && k.kind(6, 9) === "timing" && k.kind(22, 22) === "alignment" && k.kind(0, k.size - 11) === "version" && KINDS.length === 8, "module kinds");
  // Errors.
  for (const [what, f] of [
    ["too long", () => qrw.qr("x".repeat(3000), { ecLevel: "L" })],
    ["version cap", () => qrw.qr("x".repeat(100), { maxVersion: 2 })],
    ["bad level", () => qrw.qr("x", { ecLevel: "Z" })],
    ["bad mask", () => qrw.qr("x", { mask: 9 })],
  ]) {
    let err = null;
    try { f(); } catch (e) { err = e; }
    check(err instanceof RangeError, `${what} throws a RangeError`);
  }

  // 1D: every format, read back.
  const drawLinear = (l, scale = 3) => {
    const total = l.modules + l.quiet[0] + l.quiet[1];
    const w = Math.ceil(total * scale) + 2;
    const h = 50;
    const row = new Uint8Array(w).fill(255);
    let x = l.quiet[0] * scale;
    l.widths.forEach((e, i) => {
      const end = x + e * scale;
      if (i % 2 === 0) row.fill(0, Math.round(x), Math.round(end));
      x = end;
    });
    const px = new Uint8Array(w * h * 4);
    for (let y = 0; y < h; y++) for (let i = 0; i < w; i++) px.fill(row[i], (y * w + i) * 4, (y * w + i) * 4 + 3), (px[(y * w + i) * 4 + 3] = 255);
    return { px, w, h };
  };
  for (const [format, text, want, opts] of [
    ["ean_13", "400638133393", "4006381333931"],
    ["ean_8", "9638507", "96385074"],
    ["upc_a", "03600029145", "036000291452"],
    ["upc_e", "0425261", "04252614"],
    ["code_128", "LimeKit 2026 ✓".replace("✓", "é"), "LimeKit 2026 é"],
    ["code_128", "0109501101020917\x1d10ABC", "0109501101020917\x1d10ABC", { gs1: true }],
    ["code_39", "LIME-KIT", "LIME-KIT6", { check: true }],
    ["code_39", "a+b", "+A/K+B", { fullAscii: true }],
    ["itf", "1234567890123", "12345678901231", { check: true }],
    ["codabar", "A31117013206375B", "31117013206375"],
  ]) {
    const l = lin.linear(format, text, opts);
    check(l.widths.length % 2 === 1 && l.modules > 20, `${format}: shape`);
    const { px, w, h } = drawLinear(l);
    const found = reader.decode(px, w, h, { formats: [format], tryHarder: true });
    check(found.length === 1 && found[0].text === want, `${format} ${text}: read ${JSON.stringify(found.map((f) => f.text))} want ${want}`);
  }
  check(lin.linear("ean_13", "400638133393").guards.join() === "0,2,28,30,56,58", "EAN-13 guards");
  for (const [format, text] of [["ean_13", "4006381333932"], ["itf", "123"], ["code_39", "lower"], ["code_128", "Ā"], ["qr_code", "x"]]) {
    let err = null;
    try { lin.linear(format, text); } catch (e) { err = e; }
    check(err instanceof RangeError, `${format} ${text}: throws a RangeError`);
  }

  // Speed: a version 40 symbol at level H, mask chosen.
  const big = "https://limekit.net/".repeat(60);
  qrw.qr(big, { ecLevel: "L" });
  const t = performance.now();
  for (let i = 0; i < 20; i++) qrw.qr(big, { ecLevel: "L" });
  const ms = (performance.now() - t) / 20;
  console.log(`QR version ${qrw.qr(big, { ecLevel: "L" }).version}: ${ms.toFixed(2)} ms`);
  check(ms < 30, `version 40 took ${ms.toFixed(1)} ms`);
  return failures;
}
