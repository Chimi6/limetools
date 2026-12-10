# pdf in the browser

`pdf.wasm` edits PDF files inside the visitor's browser: merge, split,
reorder, rotate, delete and insert pages; draw text (the 14 standard fonts,
or any TrueType or OpenType font, subset to the glyphs used), images (JPEG
as it is, PNG with transparency), rectangles, ellipses, lines and SVG
paths with opacity and blend modes; read and write the document
information and XMP metadata; open encrypted files (RC4 and AES, user or
owner password) and save them encrypted with AES-256 or not at all. Files
never leave the machine. The module has no dependencies and no JavaScript
beyond `pdf.js`, the one small file that moves bytes in and out.

It replaces pdf-lib in LimeKit's PDF tools: 40 to 60 times faster on large
files, a little smaller, with encryption, object streams and Unicode text
that pdf-lib does not have (numbers below).

## Use it on a page

Put `pdf.wasm` and `pdf.js` next to your page (served over HTTP(S):
browsers refuse to fetch a module from `file://`) and:

```html
<script type="module">
  import { PdfModule } from "./pdf.js";
  const pdf = await PdfModule.load(new URL("./pdf.wasm", import.meta.url));

  // Merge two files, stamp every page, protect the result.
  const [a, b] = await Promise.all([fileA, fileB].map((f) => pdf.openBlob(f)));
  const out = pdf.create();
  out.copyPages(a, [...Array(a.pageCount).keys()]);
  out.copyPages(b, [...Array(b.pageCount).keys()]);
  const font = out.embedStandardFont("Helvetica-Bold");
  for (let i = 0; i < out.pageCount; i++) {
    out.drawText(i, "DRAFT", { x: 200, y: 400, size: 60, font, color: [0.8, 0, 0], opacity: 0.25, rotate: 45 });
  }
  const blob = out.saveBlob({ encrypt: { userPassword: "open sesame" } });
  for (const d of [a, b, out]) d.close();
</script>
```

`index.html` in this folder is a complete page: pick PDFs, merge them,
turn or stamp the pages, protect or unlock, download.

## API (`pdf.js`)

Everything is synchronous once the module is loaded (but `openBlob`). A
document lives inside the module until `close()`.

**`PdfModule`**

- `PdfModule.load(source)`: `source` is a URL, a `Response`, an
  `ArrayBuffer` or a `Uint8Array` of `pdf.wasm`.
- `pdf.version`: e.g. `"0.1.0"`.
- `pdf.open(bytes, { password })`: a `PdfDocument` from a `Uint8Array` or
  `ArrayBuffer`. Damaged files are repaired as they open (a broken or
  missing cross-reference table is rebuilt by scanning). Throws a
  `PdfError` whose `code` is `not-pdf`, `password` (encrypted, and the
  password, empty by default, opens it neither as user nor as owner),
  `unsupported` or `damaged`.
- `pdf.openBlob(blob, { password })`: the same from a `Blob` or `File`,
  streamed straight into the module's memory (no intermediate copy of a
  large file).
- `pdf.create()`: a new, empty document.

**`PdfDocument`**: pages are 0-based indexes.

- `pageCount`, `page(i)` (`{ mediaBox, cropBox, rotation }`, boxes as
  `{ x, y, width, height }`, the crop box being the media box when there is
  none), `pages()`.
- `security`: null, or how the file was encrypted when opened:
  `{ method: "rc4" | "aes-128" | "aes-256", revision, bits, owner,
  permissions: { print, modify, copy, annotate, fillForms, accessibility,
  assemble, printHighQuality } }`. `encrypted` is `security !== null`.
- Pages: `setRotation(i, degrees)` (any multiple of 90, normalised),
  `setMediaBox(i, x, y, w, h)`, `setCropBox(i, x, y, w, h)`,
  `removePage(i)`, `movePage(from, to)`, `reorder([indexes])` (a page
  listed twice is duplicated), `insertPage(at, [w, h])` and
  `addPage([w, h])` (blank, US Letter by default; return the index),
  `duplicatePage(i, at)`.
- `copyPages(source, [indexes], at = end)`: copies pages of another open
  document (or of this one, duplicating), returning the new indexes.
  Everything the pages use (fonts, images, forms) comes along, copied once
  however many pages or calls share it; links to pages that are not copied
  are dropped.
- Fonts: `embedStandardFont(name)` (one of `STANDARD_FONTS`: Helvetica,
  Times, Courier in four styles, Symbol, ZapfDingbats; text in them is
  Windows-1252, other characters become `?`), `embedFont(bytes, { face })`
  (TrueType, CID-keyed OpenType, or a face of a collection: any Unicode
  text, subset on save, with a ToUnicode map so the text can be searched
  and copied). A `PdfFont` has `widthOfTextAtSize(text, size)`,
  `heightAtSize(size, { descender })` and `sizeAtHeight(height)`.
- Images: `embedImage(bytes)` (also `embedPng`, `embedJpg`): a JPEG goes
  in unchanged, a PNG as compressed samples with its alpha as a soft mask.
  A `PdfImage` has `width` and `height` in pixels.
- Drawing, in PDF points with y up, as pdf-lib draws: `drawText(i, text,
  { x, y, size, font, color, opacity, rotate })` (one line, its baseline
  starting at x, y), `drawImage(i, image, { x, y, width, height, rotate,
  opacity })`, `drawRectangle(i, { x, y, width, height, rotate, color,
  borderColor, borderWidth, borderLineCap, opacity, borderOpacity,
  blendMode })`, `drawEllipse(i, { x, y, xScale, yScale, ... })`,
  `drawCircle(i, { x, y, size, ... })`, `drawSvgPath(i, d, { x, y, scale,
  rotate, ... })` (every SVG path command, arcs included; SVG's y axis
  points down), `drawLine(i, { start, end, thickness, color, opacity,
  lineCap })`. `rotate` is in degrees, counter-clockwise about the anchor
  (the bottom-left corner, the baseline start, an ellipse's centre, a
  path's origin). Colors are `[r, g, b]` with components 0 to 1;
  `blendMode` is one of `BLEND_MODES`. A page's existing content is
  wrapped in `q`/`Q` the first time something is drawn on it.
- Metadata: `getInfo()` (every entry as text; dates in PDF form, which
  `parsePdfDate` reads), `setInfo(key, value)` (a string, a `Date`, or
  null to remove), `removeInfo()`, `hasXmp`, `getXmp()`, `setXmp(text |
  bytes | null)`. Removed metadata streams are not written.
- `save(options)` returns a `Uint8Array`, `saveBlob(options)` a `Blob`:
  - `objectStreams` (default true): objects in compressed object streams
    with a cross-reference stream (PDF 1.5 and later); false writes a
    classic table.
  - `compress` (default true): streams stored without a filter are
    deflated.
  - `encrypt: { userPassword, ownerPassword, permissions }`: AES-256
    (revision 6). The owner password defaults to the user's; each
    permission defaults to true. Without `encrypt` the output is not
    encrypted, whatever the input was: opening with the password and
    saving is how a file is unlocked.

  Saving writes everything reachable from the catalog, renumbered, and
  nothing else: replaced metadata, removed pages and unused objects go.
  The same document saved twice gives the same bytes (apart from the
  random salts of encryption).
- `close()` frees the document.

**Helpers**: `permissionBits(permissions)` (the /P value),
`pdfDate(date)`, `parsePdfDate(text)`, `PdfError` (`code`, `message`).

A call that runs the module out of memory traps; the loader then replaces
the instance, the call throws a `PdfError` with code `lost`, and documents
open at the time are gone.

## Size and speed

`pdf.wasm` is 450 KB, 159 KB with brotli (`size-budget` holds it under
470,000 bytes); `pdf.js` adds 5 KB. pdf-lib 1.17.1 is 525 KB minified,
166 KB with brotli (161.6 KB as LimeKit's bundler splits it with pako),
without encryption, object streams, or any font beyond the standard 14
(which needs @pdf-lib/fontkit, another 700 KB).

Node 26 on an i7-13700K, median of five runs (`bench/pdf/bench.mjs`, on
Sublime's bench files):

| task | limetools pdf | pdf-lib 1.17.1 | output, ours / pdf-lib |
|---|--:|--:|--:|
| open + save, 300 pages of text (xbase14, 3.3 MB) | 14 ms | 900 ms | 2.85 / 2.93 MB |
| open + save, a 42.7 MB photo (dphoto) | 26 ms | 827 ms | same |
| open + save, 239 pages (xstory, 3.1 MB) | 20 ms | 29 ms | 0.25 / 3.0 MB |
| merge three files, 778 pages | 42 ms | 1,002 ms | 3.3 / 6.1 MB |
| stamp 300 pages (two texts, a rectangle, rotate) | 21 ms | 1,398 ms | 2.9 / 5.7 MB |
| create 300 pages of 40 lines each | 23 ms | 257 ms | 0.14 / 0.31 MB |

Headless Firefox times are in `crates/pdf/README.md`.

`opt-level` is the workspace's `"s"`: `"z"` saved 2.5 KB with brotli and
cost 25 to 60% of the speed (`crates/pdf/README.md`, "Size").

## Licence

GNU AGPL 3.0 or later (`LICENSE`, `LICENSING.md`). The module includes
Sublime's PDF object parser, stream filters, DEFLATE and font subsetter,
also AGPL and by the same author.
