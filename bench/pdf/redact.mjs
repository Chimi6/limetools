// Redaction check and timing (development only): every occurrence of the
// terms is found with the module's own text positions and redacted, the
// metadata scrubbed, and the result checked three ways: pdftotext
// (poppler), a raw grep of every stream qpdf --qdf decompresses, and the
// module's own extractor. Also counts the words outside the boxes that
// are still selectable text.
//
//   node bench/pdf/redact.mjs WASM FILE OUT TERM...

import { execFileSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PdfModule } from "../../wasm/pdf/pdf.js";

const [wasmPath, file, out, ...terms] = process.argv.slice(2);
const pdf = await PdfModule.load(readFileSync(wasmPath));
const bytes = readFileSync(file);

const t0 = performance.now();
const doc = pdf.open(bytes);
let matches = 0;
const reports = [];
for (let i = 0; i < doc.pageCount; i++) {
  const text = doc.pageText(i);
  const boxes = terms.flatMap((term) => doc.findText(i, term, { text })).flatMap((m) => { matches++; return m.boxes; });
  if (!boxes.length) continue;
  reports.push({ page: i + 1, ...doc.redactPage(i, boxes) });
}
const scrubbed = doc.scrubText(terms);
const saved = doc.save();
const ms = performance.now() - t0;
writeFileSync(out, saved);
doc.close();

const flattened = reports.filter((r) => r.flatten);
const glyphs = reports.reduce((n, r) => n + r.glyphs, 0);
console.log(`${file}: ${matches} matches on ${reports.length} pages, ${glyphs} glyphs removed, ${scrubbed} strings scrubbed, ${flattened.length} pages left for flattening; ${ms.toFixed(0)} ms; ${bytes.length} -> ${saved.length} bytes`);
for (const r of flattened) console.log(`  page ${r.page}: ${r.flatten}`);

const norm = (s) => s.toLowerCase().replace(/\s+/g, "");
const count = (hay, term) => hay.split(norm(term)).length - 1;
const before = norm(execFileSync("pdftotext", [file, "-"]).toString());
const after = norm(execFileSync("pdftotext", [out, "-"]).toString());
const qdf = join(tmpdir(), `redact-qdf-${process.pid}.pdf`);
execFileSync("qpdf", ["--qdf", "--object-streams=disable", out, qdf]);
const raw = readFileSync(qdf).toString("latin1").toLowerCase();
rmSync(qdf);
const again = pdf.open(saved);
let own = "";
for (let i = 0; i < again.pageCount; i++) own += again.pageText(i).text;
own = norm(own);
let ok = true;
for (const term of terms) {
  const hits = { pdftotext: count(after, term), raw: raw.split(term.toLowerCase()).length - 1, ownExtractor: count(own, term) };
  console.log(`  "${term}": before ${count(before, term)} in pdftotext; after: ${JSON.stringify(hits)}`);
  if (hits.pdftotext || hits.raw || hits.ownExtractor) ok = false;
}
// What stays selectable: words of the original text outside the matches.
const words = execFileSync("pdftotext", [file, "-"]).toString().split(/\s+/).filter((w) => w.length > 3 && !terms.some((t) => w.toLowerCase().includes(t.toLowerCase())));
const kept = words.filter((w) => after.includes(norm(w))).length;
console.log(`  other words still selectable: ${kept} of ${words.length} (${((100 * kept) / words.length).toFixed(1)}%)`);
again.close();
process.exit(ok ? 0 : 1);
