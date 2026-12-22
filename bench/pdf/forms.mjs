// Fills in and flattens every form of the corpus, for forms.py to check
// with pypdf, poppler and qpdf. Never shipped.
// node bench/pdf/forms.mjs OUT [folder of more PDFs]   (after scripts/check-wasm.sh pdf)
import { mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { loadPdf } from "../../wasm/pdf/pdf.js";

const root = new URL("../../", import.meta.url).pathname;
const [out, more] = process.argv.slice(2);
mkdirSync(out, { recursive: true });
const pdf = await loadPdf({ full: true, read: (name) => readFileSync(join(root, "target/pdf", name)) });
const files = [];
const walk = (dir) => {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) walk(path);
    else if (/\.pdf$/i.test(name)) files.push(path);
  }
};
walk(join(root, "target/pdf-corpus") + "/");
if (more) walk(more);
const list = [];
let slowest = 0;
for (const path of files.sort()) {
  let doc;
  try {
    doc = pdf.open(readFileSync(path));
  } catch {
    continue;
  }
  const form = doc.form();
  const set = [];
  for (const f of form.fields) {
    const last = f.options.length - 1;
    if (f.kind === "text") {
      const text = "Übung 42".slice(0, f.maxLength ?? 99);
      const how = doc.setField(f.id, text);
      set.push([f.name, f.kind, text, how.clipped || f.password || f.widgets.every((w) => w.hidden), f.comb]);
    } else if ((f.kind === "dropdown" || f.kind === "list") && last >= 0) {
      const how = doc.setField(f.id, { options: [last] });
      set.push([f.name, f.kind, f.options[last].value, how.clipped || f.widgets.every((w) => w.hidden), false, f.options[last].label]);
    } else if (f.kind === "checkbox" || f.kind === "radio") {
      const w = f.widgets.find((w) => w.state);
      if (!w) continue;
      doc.setField(f.id, { widget: w.id });
      set.push([f.name, f.kind, w.state]);
    }
  }
  if (set.length) {
    const k = list.length;
    writeFileSync(join(out, `${k}.pdf`), doc.save());
    const started = performance.now();
    doc.flattenForm();
    slowest = Math.max(slowest, performance.now() - started);
    writeFileSync(join(out, `${k}-flat.pdf`), doc.save());
    list.push({ path, set });
  }
  doc.close();
}
writeFileSync(join(out, "list.json"), JSON.stringify(list));
console.log(`${list.length} forms, ${list.reduce((n, x) => n + x.set.length, 0)} fields set; the slowest flattened in ${slowest.toFixed(0)} ms`);
