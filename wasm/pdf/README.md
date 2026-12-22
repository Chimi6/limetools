# pdf in the browser

`pdf.wasm` edits PDF files inside the visitor's browser: merge, split,
reorder, rotate, delete and insert pages; draw text (the 14 standard fonts,
or any TrueType or OpenType font, subset to the glyphs used), images (JPEG
as it is, PNG with transparency), rectangles, ellipses, lines and SVG
paths with opacity and blend modes; read and write the document
information and XMP metadata; open encrypted files (RC4 and AES, user or
owner password) and save them encrypted with AES-256 or not at all; read
each page's text with every glyph's position; redact for real (what is
under a box leaves the file, the rest of the page stays text); and make
files smaller without turning pages into pictures. Files never leave the
machine. The module has no dependencies and no JavaScript
beyond `pdf.js`, the one small file that moves bytes in and out.

It replaces pdf-lib in LimeKit's PDF tools: 40 to 60 times faster on large
files, a little smaller, with encryption, object streams and Unicode text
that pdf-lib does not have (numbers below).

## Two builds

- `pdf-core.wasm` (516 KB, 177.5 KB with brotli): open, repair, save,
  page operations, drawing, metadata, encryption.
- `pdf.wasm` (958 KB, 304 KB with brotli): the core plus page text with
  positions, redaction, scrubbing, compression and filling in forms.

One `pdf.js` drives both, with the same API: `loadPdf()` loads the core,
`loadPdf({ full: true })` the full build, each once per page. On the core,
`pageText`, `findText`, `redactPage`, `scrubText`, `compress` and the form methods throw a
`PdfError` with code `needs-full`; `pdf.full` says which build is loaded.
A document belongs to the module that opened it (`copyPages` between the
two throws): carry one over with `full.open(doc.save())`.

## Use it on a page

Put `pdf-core.wasm`, `pdf.wasm` and `pdf.js` next to your page (served
over HTTP(S): browsers refuse to fetch a module from `file://`) and:

```html
<script type="module">
  import { loadPdf } from "./pdf.js";
  const pdf = await loadPdf(); // pdf-core.wasm; loadPdf({ full: true }) for pdf.wasm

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

- `loadPdf({ full, base, read })`: the module, loaded once per build and
  shared; the core by default, the full build with `full: true`. `base`
  is the folder's URL (default: `pdf.js`'s own); `read(name)` returns what
  to load instead (bytes in node). `BUILDS` names the two files.
- `PdfModule.load(source)`: `source` is a URL, a `Response`, an
  `ArrayBuffer` or a `Uint8Array` of `pdf.wasm` or `pdf-core.wasm`.
- `pdf.full`: whether the content methods are there.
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
  are dropped. The form fields shown on the pages come too, still fillable
  (one whose name another document's field has is renamed, `name (2)`; a
  signed signature becomes a picture of itself).
- `copyBookmarks(source, { under })`: after `copyPages`, the bookmarks that
  lead to copied pages, pointing at the copies; with `under`, below one
  bookmark of that name. Returns how many.
- `carried()`: what came along so far: `{ fields, renamed: [[old, new]],
  bookmarks, signatures, calculations, scripts }`.
- `extras()`: what a document has outside its pages: `{ bookmarks, fields,
  attachments, signatures, scripts, xfa }`.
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

**Forms** (0.3, the full build; `pdf.js` documents every property):

- `form()`: `{ fields, order, unplaced, xfa, signatures, scripts }`. A field
  has an `id`, `name`, `label`, `kind` (text, checkbox, radio, dropdown,
  list, button, signature), its value, options and flags, `format` and
  `calculated` (what its scripts would do: they are never run) and
  `widgets`, each a place on a page. `order` is the form's Tab order.
- `setField(id, value)`: text, `{ options: [places] }` or `{ widget: id }`.
  The value goes into the field and is drawn wherever it is shown. Returns
  `{ missing, clipped }`: characters no font has, and whether the text is
  longer than its box.
- `setFormFonts([font])`: embedded fonts for characters the form's and the
  standard fonts lack.
- `drawFields()`: draws what a form leaves to its viewer, changing no value.
- `flattenForm()`: every field becomes page content; no form is left.

The first change drops an XFA copy of the form and turns signatures into
pictures of themselves.

**Text, redaction, compression** (0.2):

- `pageText(i)`: `{ text, count, quads, starts, lengths, invisible }`.
  Glyph `k`'s text is `text.slice(starts[k], starts[k] + lengths[k])`
  (UTF-16 offsets, as JavaScript counts), its box the quad
  `quads[8k .. 8k + 8]` (baseline start, baseline end, top end, top start,
  each x then y, in PDF points of the page's default user space, y up),
  `invisible[k]` 1 for invisible text (an OCR layer). Glyphs come in
  content order, through form XObjects; `text` also holds the spaces and
  line breaks the gaps call for.
- `findText(i, term, { pad = 0.5, text })`: matches ignoring case and
  white space, `[{ glyphs, boxes }]`, the boxes (`{ x, y, width,
  height }`, user space) one per line a match is on, grown by `pad`.
  `findInText(text, term, pad)` does the same on a `pageText` result.
- `redactPage(i, boxes, { fill, paths, images, annotations })`: removes
  what is under the boxes (user space) from the file: glyphs (the rest of
  each line keeps its place and stays text), image pixels (JPEG blocks in
  the DCT domain, so the rest of a photo is unchanged; other images
  decoded and stored again losslessly), paths inside a box (`paths:
  "touched"` removes every path a box meets), annotations and form fields
  a box meets (`annotations: false` keeps them), the content of forms
  under it; clips the page to the outside of the boxes and paints them in
  `fill` (default black, null for none). `images: "remove"` drops whole
  images instead of pixels. Returns `{ glyphs, images, paths,
  annotations, forms, flatten }`; `flatten` is null, or the reason the
  page could not be redacted safely (an image under a box in a format the
  module does not decode, JBIG2, CCITT or JPEG 2000; a font whose metrics
  are not known near a box), in which case the page is unchanged and the
  caller should flatten it to an image.
- `scrubText(terms, replacement = "")`: replaces the terms (case ignored)
  in every text string and XMP packet: document information, bookmarks,
  form field values, annotation contents, alternate texts. Returns how
  many strings changed.
- `compress(options | preset)`: makes the document smaller in place
  (save afterwards) without rasterising: `maxDpi` and `threshold` (images
  shown above `maxDpi × threshold` are resampled to `maxDpi`),
  `jpegQuality` (photographic images become JPEG at it; null keeps every
  image lossless; flat ones stay Flate with PNG predictors; JPEGs not
  resampled are re-coded losslessly with optimal Huffman tables),
  `recompressStreams`, `mergeDuplicates`, `dropUnused`, `strip`
  (thumbnails, private application data): all true by default. Presets in
  `COMPRESS_PRESETS`: `lossless`, `light` (150 dpi, quality 82),
  `balanced` (120, 68), `strong` (96, 50). Returns `{ images,
  imagesResampled, imagesToJpeg, streams, duplicates, resourcesDropped,
  imageBytesBefore, imageBytesAfter, streamBytesBefore, streamBytesAfter }`.
- `viewTransform(i, extraRotation = 0)`: `{ matrix, width, height }`,
  from user space to the page as shown (crop box, `/Rotate` plus
  `extraRotation`, top-left origin, y down, points), to map boxes drawn on
  a rendered page into user space and back. `viewTransform(page(i),
  extra)` is exported too.

**Helpers**: `permissionBits(permissions)` (the /P value),
`pdfDate(date)`, `parsePdfDate(text)`, `PdfError` (`code`, `message`).

A call that runs the module out of memory traps; the loader then replaces
the instance, the call throws a `PdfError` with code `lost`, and documents
open at the time are gone.

## Size and speed

`pdf.wasm` is 958 KB, 379 KB gzipped, 304 KB with brotli (`size-budget`
holds it under 1,000,000 bytes); `pdf-core.wasm` is 516 KB, 214 KB gzipped,
177.5 KB with brotli (`size-budget-core`: 540,000): the interpreter,
redaction, compression, forms and Sublime's JPEG codec are the difference (see
`crates/pdf/README.md`); `pdf.js` adds 10 KB. pdf-lib 1.17.1 is 525 KB minified,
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

Headless Firefox times are in `crates/pdf/README.md`, with redaction
(14 pages, 465 matches, 157 ms) and compression numbers against the
rasterising compressor, Ghostscript and qpdf.

`opt-level` is the workspace's `"s"`: `"z"` saved 2.5 KB with brotli and
cost 25 to 60% of the speed (`crates/pdf/README.md`, "Size").

## Licence

GNU AGPL 3.0 or later (`LICENSE`, `LICENSING.md`). The module includes
Sublime's PDF object parser, stream filters, DEFLATE and font subsetter,
also AGPL and by the same author.
