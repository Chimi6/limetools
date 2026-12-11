// Compression benchmark (development only): the module's presets against
// the rasterising compressor LimeKit used before 0.2 (every page rendered
// at the preset's DPI and stored as one JPEG; emulated here with
// Ghostscript's renderer, the pages assembled by this module), Ghostscript's
// pdfwrite (/ebook, /screen) and qpdf (lossless). Sizes in bytes and wall
// times (median of three, node 26 for the module).
//
//   node bench/pdf/compress.mjs WASM FILE...
//   node bench/pdf/compress.mjs WASM --make-scan IN OUT DPI   (a scan-like PDF:
//       IN's pages rendered at DPI as JPEG quality 85, one image a page)
//
// Needs gs and qpdf on the PATH for their columns (skipped otherwise).

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { PdfModule } from "../../wasm/pdf/pdf.js";

const [wasmPath, ...args] = process.argv.slice(2);
const pdf = await PdfModule.load(readFileSync(wasmPath));
const has = (tool) => { try { execFileSync(tool, ["--version"], { stdio: "ignore" }); return true; } catch { return false; } };
const gs = has("gs"), qpdf = has("qpdf");

function median(f, runs = 3) {
  const times = [];
  let out;
  for (let i = 0; i < runs; i++) {
    const t = performance.now();
    out = f();
    times.push(performance.now() - t);
  }
  times.sort((a, b) => a - b);
  return { out, ms: times[Math.floor(runs / 2)] };
}

/** Pages of `file` rendered at `dpi` as JPEGs of `quality` (0-100), assembled into a PDF. */
function rasterise(file, dpi, quality) {
  const dir = mkdtempSync(join(tmpdir(), "raster-"));
  try {
    execFileSync("gs", ["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=jpeg", `-r${dpi}`, `-dJPEGQ=${quality}`, "-dTextAlphaBits=4", "-dGraphicsAlphaBits=4", `-sOutputFile=${join(dir, "p%04d.jpg")}`, file]);
    const src = pdf.open(readFileSync(file));
    const out = pdf.create();
    const pages = readdirSync(dir).filter((f) => f.endsWith(".jpg")).sort();
    pages.forEach((name, i) => {
      const info = src.page(i);
      const vt = src.viewTransform(i);
      const image = out.embedJpg(readFileSync(join(dir, name)));
      out.addPage([vt.width, vt.height]);
      out.drawImage(i, image, { x: 0, y: 0, width: vt.width, height: vt.height });
      void info;
    });
    const bytes = out.save();
    src.close();
    out.close();
    return bytes;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

if (args[0] === "--make-scan") {
  const [, input, output, dpi] = args;
  writeFileSync(output, rasterise(input, Number(dpi), 85));
  console.log(`${output}: ${statSync(output).size} bytes`);
  process.exit(0);
}

const LEVELS = { light: [150, 82], balanced: [120, 68], strong: [96, 50] };
const rows = [];
for (const file of args) {
  const bytes = readFileSync(file);
  const row = { file: basename(file), original: bytes.length, cells: {} };
  for (const preset of ["lossless", "light", "balanced", "strong"]) {
    const { out, ms } = median(() => {
      const doc = pdf.open(bytes);
      doc.compress(preset);
      const saved = doc.save();
      doc.close();
      return saved;
    });
    row.cells[`ours ${preset}`] = [out.length, ms];
  }
  if (gs) {
    for (const [level, [dpi, q]] of Object.entries(LEVELS)) {
      const { out, ms } = median(() => rasterise(file, dpi, q), 1);
      row.cells[`raster ${level}`] = [out.length, ms];
    }
    for (const setting of ["ebook", "screen"]) {
      const target = join(tmpdir(), `gs-${process.pid}.pdf`);
      const { ms } = median(() => execFileSync("gs", ["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=pdfwrite", `-dPDFSETTINGS=/${setting}`, `-sOutputFile=${target}`, file]), 1);
      row.cells[`gs /${setting}`] = [statSync(target).size, ms];
      rmSync(target);
    }
  }
  if (qpdf) {
    const target = join(tmpdir(), `qpdf-${process.pid}.pdf`);
    const { ms } = median(() => execFileSync("qpdf", ["--recompress-flate", "--compression-level=9", "--object-streams=generate", "--optimize-images", file, target]), 1);
    row.cells["qpdf"] = [statSync(target).size, ms];
    rmSync(target);
  }
  rows.push(row);
}

const columns = [...new Set(rows.flatMap((r) => Object.keys(r.cells)))];
console.log(`| file | original | ${columns.join(" | ")} |`);
console.log(`|---|--:|${columns.map(() => "--:").join("|")}|`);
const kb = (n) => `${(n / 1024).toFixed(0)} KB`;
for (const r of rows) {
  console.log(`| ${r.file} | ${kb(r.original)} | ${columns.map((c) => (r.cells[c] ? `${kb(r.cells[c][0])}, ${r.cells[c][1].toFixed(0)} ms` : "")).join(" | ")} |`);
}
