// The benchmark suite, shared by node (bench.mjs) and the browser
// (bench.html): the same operations through the pdf module and pdf-lib.
//   files: { name: Uint8Array } of the inputs
//   lib:   pdf-lib's exports;  pdf: a loaded PdfModule
// Each task returns the output's size; times are the median of `runs`.

const now = () => performance.now();

export async function runSuite({ files, lib, pdf, runs = 5, log = console.log }) {
  const { PDFDocument, StandardFonts, rgb, degrees } = lib;
  const tasks = [];
  const add = (name, ours, theirs) => tasks.push({ name, ours, theirs });

  for (const [name, bytes] of Object.entries(files)) {
    add(`load+save ${name}`,
      () => { const d = pdf.open(bytes); const out = d.save(); d.close(); return out.length; },
      async () => { const d = await PDFDocument.load(bytes, { updateMetadata: false }); return (await d.save()).length; });
  }
  const mergeInputs = Object.entries(files).filter(([n]) => /xgs|xstory|xbase14/.test(n)).map(([, b]) => b);
  if (mergeInputs.length) {
    add(`merge ${mergeInputs.length} files`,
      () => {
        const out = pdf.create();
        for (const b of mergeInputs) { const s = pdf.open(b); out.copyPages(s, [...Array(s.pageCount).keys()]); s.close(); }
        const bytes = out.save(); out.close(); return bytes.length;
      },
      async () => {
        const out = await PDFDocument.create({ updateMetadata: false });
        for (const b of mergeInputs) { const s = await PDFDocument.load(b, { updateMetadata: false }); (await out.copyPages(s, s.getPageIndices())).forEach((p) => out.addPage(p)); }
        return (await out.save()).length;
      });
  }
  const drawn = files["xbase14.pdf"] ?? Object.values(files)[0];
  add("stamp 300 pages (text, rect, rotate)",
    () => {
      const d = pdf.open(drawn);
      const font = d.embedStandardFont("Helvetica-Bold");
      const n = Math.min(300, d.pageCount);
      for (let i = 0; i < n; i++) {
        d.drawText(i, "CONFIDENTIAL", { x: 100, y: 300, size: 48, font, color: [0.8, 0.1, 0.2], opacity: 0.3, rotate: 45 });
        d.drawRectangle(i, { x: 20, y: 20, width: 100, height: 20, color: [1, 1, 0], opacity: 0.4, blendMode: "Multiply" });
        d.drawText(i, `Page ${i + 1} of ${n}`, { x: 280, y: 20, size: 10, font });
        d.setRotation(i, 90);
      }
      const out = d.save(); d.close(); return out.length;
    },
    async () => {
      const d = await PDFDocument.load(drawn, { updateMetadata: false });
      const font = await d.embedFont(StandardFonts.HelveticaBold);
      const pages = d.getPages().slice(0, 300);
      pages.forEach((p, i) => {
        p.drawText("CONFIDENTIAL", { x: 100, y: 300, size: 48, font, color: rgb(0.8, 0.1, 0.2), opacity: 0.3, rotate: degrees(45) });
        p.drawRectangle({ x: 20, y: 20, width: 100, height: 20, color: rgb(1, 1, 0), opacity: 0.4, blendMode: lib.BlendMode.Multiply });
        p.drawText(`Page ${i + 1} of ${pages.length}`, { x: 280, y: 20, size: 10, font });
        p.setRotation(degrees(90));
      });
      return (await d.save()).length;
    });
  add("create 300 pages of text",
    () => {
      const d = pdf.create();
      const font = d.embedStandardFont("Times-Roman");
      for (let i = 0; i < 300; i++) { d.addPage([612, 792]); for (let l = 0; l < 40; l++) d.drawText(i, `Line ${l} of page ${i}: the quick brown fox`, { x: 72, y: 740 - l * 16, size: 12, font }); }
      const out = d.save(); d.close(); return out.length;
    },
    async () => {
      const d = await PDFDocument.create({ updateMetadata: false });
      const font = await d.embedFont(StandardFonts.TimesRoman);
      for (let i = 0; i < 300; i++) { const p = d.addPage([612, 792]); for (let l = 0; l < 40; l++) p.drawText(`Line ${l} of page ${i}: the quick brown fox`, { x: 72, y: 740 - l * 16, size: 12, font }); }
      return (await d.save()).length;
    });

  const median = (xs) => xs.sort((a, b) => a - b)[Math.floor(xs.length / 2)];
  const rows = [];
  for (const t of tasks) {
    const ours = [], theirs = [];
    let oursSize = 0, theirsSize = 0, theirsError = null;
    for (let r = 0; r < runs; r++) {
      let s = now(); oursSize = await t.ours(); ours.push(now() - s);
      if (theirsError) continue;
      try { s = now(); theirsSize = await t.theirs(); theirs.push(now() - s); } catch (e) { theirsError = String(e.message ?? e).slice(0, 60); }
    }
    const row = { task: t.name, ours: median(ours), theirs: theirs.length ? median(theirs) : null, oursSize, theirsSize, theirsError };
    rows.push(row);
    log(`${row.task}: limetools ${row.ours.toFixed(1)} ms, ${oursSize} B | pdf-lib ${row.theirs?.toFixed(1) ?? "-"} ms, ${theirsSize} B${theirsError ? ` (${theirsError})` : ""}`);
  }
  return rows;
}
