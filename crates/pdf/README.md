# limetools-pdf

PDF editing for LimeKit's PDF tools: open (damaged files repaired,
cross-reference and object streams, incremental updates, RC4 and AES
encryption), page operations (copy across documents, reorder, rotate,
delete, insert, boxes), drawing (standard 14 fonts, embedded TrueType and
OpenType subsets, JPEG and PNG, shapes and SVG paths with opacity and blend
modes), metadata (Info and XMP), and saving as a compact, deterministic
full rewrite with object streams, optionally AES-256 encrypted.

From 0.2: a content-stream interpreter, text extraction with each
glyph's position, **true redaction** (text, image pixels, paths,
annotations and form content under a box taken out of the file; the rest
of the page untouched and still text), scrubbing of metadata, and
**compression** that never rasterises a page (images resampled and
re-encoded where the pages show them, JPEGs re-coded losslessly, streams
deflated harder, duplicates merged, unused resources dropped). The
browser API is in `wasm/pdf/README.md`.

## Sublime

The module sits on Sublime, the owner's converter, pinned by tag
(`sublime = { git = …, tag = "v1.1.4" }`). Shared, used from Sublime and
not duplicated here:

- the object types and parser (`sublime::io::pdf::object`: `Object`,
  `Dictionary`, `Parser`), including indirect objects and streams;
- the stream decoders (`filter::decode`: Flate with predictors, LZW,
  ASCIIHex, ASCII85, RunLength, DCT passed through);
- DEFLATE in both directions (`io::deflate`) and Adler-32;
- the TrueType and CID-keyed CFF parser and subsetter (`io::font`);
- the PNG decoder, the JPEG header reader, the core-font AFM width and
  encoding tables;
- from 0.2: the content-stream lexer (`io::pdf::lexer`), the standard
  encodings and the Adobe Glyph List (`io::pdf::tables`), the JPEG
  decoder and encoder (`io::jpeg`, for images that are resampled) and
  DEFLATE's slowest search (`Level::Max`).

Temporary, here until Sublime publishes its stable `sublime::pdf` facade
(agreed with its maintainers: object model and decryption-for-reading are
Sublime's; editing and encryption-for-writing are limetools'), each marked
`TEMPORARY(sublime)` in the source, about 1,400 lines:

- `cos::xref`: cross-reference loading and rebuild (Sublime's `Document`
  does this but keeps its entries and trailer private and refuses
  encrypted files);
- `cos::write`: a general object serialiser (Sublime's writer formats its
  own pages only);
- `crypt::Decryptor`: decryption for reading (the security handler,
  revisions 2 to 6);
- dictionary setters, and a lenient retry around Sublime's parser for
  objects with stray tokens (`/Name with space`, `1 0 R 0 R`), which
  pdf.js and qpdf accept and Sublime 1.1.4 refuses.

From Sublime 1.2.0 the dependency becomes
`default-features = false, features = ["pdf"]`, compiling only the PDF
family.

## Studied

Written from scratch after reading ISO 32000-1 and 32000-2 (cross
references, object streams, the standard security handler with
Algorithms 2 to 13 and 2.B, content streams, fonts, images), qpdf (page
tree flattening with inherited attributes pushed down, the corpus and its
damaged files), pdf.js's parser and `XRef` (recovery by scanning, lenient
tokens), lopdf and pikepdf (object model, garbage collection on save),
pdf-lib (the drawing model LimeKit's code is written against: anchors,
rotation about the anchor, line widths scaled by the path's transform),
PDFBox and MuPDF (object stream writing, crypt filters). The crypto
(`crypt::aes`, `rc4`) follows FIPS 197 (AES); MD5 and SHA-2 are
limetools' own `hash` module.

For 0.2: MuPDF's `pdf-redact.c` and its text device (glyph removal by
`TJ` adjustment, image and line-art options), iText pdfSweep (cleaning by
region, clipping), PDFBox's `PDFTextStripper` and content stream
rewriting, pdf.js's `evaluator.js` and font loading (encodings, CMaps,
Type3), poppler's `TextOutputDev` (spacing heuristics, checked against
`pdftotext`), Ghostscript's pdfwrite downsampling (`/screen`, `/ebook`:
bicubic over a threshold, DCT for colour), qpdf (`--recompress-flate`,
`--optimize-images`), `jpegtran` and libjpeg's `jdhuff.c`/`jdphuff.c`
(coefficient transcoding; ITU-T T.81 Annexes F, G and K.2). Unlike MuPDF,
partly covered paths and shadings are clipped rather than left whole and
JPEGs keep every block outside the box; unlike Ghostscript, nothing is
ever re-rendered (fonts, text and vector art are untouched) and flat
images stay lossless; unlike qpdf, images are resampled.

## Content: text, redaction, compression (0.2)

- **Interpreter** (`interp`, `content`, `fonts`): one pass over a
  content stream through the graphics and text state (§8, §9 of ISO
  32000-1: `q Q cm`, the text matrices, `Tc Tw Tz TL Ts Tr Tf`, `Td TD Tm
  T*`, `Tj TJ ' "`, paths and clips, `Do`, inline images, `sh`, marked
  content), reporting what each operator puts where on the page. Fonts:
  simple fonts by their encoding (base encodings, `/Differences` through
  the Adobe Glyph List, a Type1 program's built-in encoding), composite
  fonts through `Identity`, the Unicode, Shift_JIS and EUC CMaps or an
  embedded CMap with `usecmap`; ToUnicode first for text; `/Widths`,
  `/W`/`/DW`, `/W2`/`/DW2` for vertical writing, the core fonts' AFM
  widths, Type3 font matrices; glyph boxes from the descriptor's ascent
  and descent or the font box. A font whose codes or widths had to be
  guessed is marked inexact.
- **Text** (`Document::page_text`): every glyph in content order through
  form XObjects, with its text and its quad in default user space, and
  the page's text with spaces and line breaks where the gaps say (within
  a fraction of the font size, as pdftotext). `PageText::find` matches a
  term ignoring case and white space (a name broken over two lines is
  found) and `boxes` turns a match into one box per line.
- **Redaction** (`Document::redact_page`, `redact.rs` has the details):
  glyphs whose boxes (less 30% of the advance at each end and 15% of the
  height) meet a box leave their `Tj`/`TJ`/`'`/`"`, replaced by a `TJ`
  adjustment of exactly their advance, so the rest of the line keeps its
  place; marked content loses `/ActualText`, `/Alt`, `/E`. Paths inside a
  box go (all that meet one with `PathMode::Touched`); images under a box
  are blanked in a copy for that placement: **JPEGs in the DCT domain**
  (`jpeg.rs`: the 8x8 blocks under the box blanked, every other block
  kept bit for bit, any colour space, CMYK too), other images decoded,
  blanked and stored again as Flate with PNG predictors; soft masks with
  them; inline images likewise; form XObjects that meet a box are
  redacted recursively into a copy; annotations that meet a box go with
  their form fields, and so do the page's thumbnail and piece info. The
  page is clipped to the outside of the boxes (so a shading or a partly
  covered path cannot paint inside them), the boxes painted, and the
  originals of everything changed are unreachable, so not saved. A page
  the interpreter cannot vouch for (an image it cannot decode under a box:
  JBIG2, CCITT, JPEG 2000; inexact font metrics near a box; a tiling
  pattern holding text; a form loop) is left untouched and named in the
  report, for the caller to flatten instead.
- **Scrubbing** (`Document::scrub_text`): every text string of every
  object (information dictionary, bookmarks, form values, annotation
  contents, alternate texts) and every XMP packet, case ignored.
- **Compression** (`Document::compress`, `compress.rs`): each image's
  effective resolution is surveyed where the pages draw it (the lowest of
  its placements, through forms); above `max_dpi` times `threshold` it is
  resampled (a Mitchell-Netravali cubic widened by the scale); a
  photographic image (8-bit grey or RGB, 256 colours or more, no colour
  key) becomes JPEG at the quality given, a flat one (charts, screenshots)
  stays lossless as Flate with a PNG predictor per row; JPEGs that are not
  resampled are re-coded with optimal Huffman tables (lossless, like
  `jpegtran -optimize`); other streams are deflated with Sublime's slowest
  search; equal objects and streams are merged to a fixed point; resources
  no operator names are dropped; thumbnails and `PieceInfo` go. Every
  change is kept only when it is smaller.

## Forms and bookmarks (0.3)

- **Copying** (`carry`, both builds): before a page is copied its widgets
  are registered with the chain of fields above them, so that every
  reference to them lands; the chain is then rebuilt without the widgets
  of other pages. The form's default appearance and alignment move down to
  the fields, their fonts into the target's `DR` (one that differs under a
  taken name is renamed, and the `DA` strings with it). Names are kept
  unique by document. The options of a radio group go by its widgets'
  places and are rebuilt with them. A calculation that names renamed fields
  would add up another document's: it is dropped and counted.
- **Reading** (`forms`): the tree is put right first (widgets on a page no
  field lists, `Parent` against `Kids`, loops, direct dictionaries). Fields
  of one name are one field.
- **Appearances** (`look`): drawn for every widget of a changed field. A
  form font is used only for characters it surely has: the encoding for
  fonts that are not embedded, the program's character map or `CharSet` for
  embedded ones, the ToUnicode map for composite ones.
- **The first change** drops the XFA copy, `NeedAppearances` (every field is
  drawn here instead) and the reader rights, and turns signatures into
  stamps that look the same: a full rewrite cannot keep them valid.
- **Flattening** paints each widget's appearance on its page (§12.5.5) and
  blanks every widget and field object, so that nothing (the structure tree,
  an action) leads to a value.

Studied for it: ISO 32000-1 §12.7, pdf.js's `annotation.js`, PDFBox's
`AppearanceGeneratorHelper`, pdf-lib's `appearances.ts`.

Checked by `tests/carry.rs`, `tests/forms.rs` (fixtures, the corpus, a
fuzzer: `PDF_FUZZ=100000`), and by other programs with `bench/pdf/forms.mjs`
and `forms.py`: pypdf read back 1,302 of 1,304 values of the corpus's 183
forms, `pdftotext` found 786 of 788 on the flattened pages (two boxes are a
point wide).

## Design

- **Lazy loading.** Opening reads the cross references and the page tree
  only; an object is parsed when first used, an object stream unpacked
  when one of its objects is. A 42.7 MB photo opens in well under a
  millisecond natively; its image stream is never tokenised.
- **Repair.** A missing or wrong cross-reference table, an offset that
  does not point at its object, or a reference past the table's end
  rebuilds the table by scanning the file once. Pages listed twice are
  kept twice; loops in the tree are cut.
- **Zero-copy streams.** A stream read from a file stays a range of the
  file's bytes, shared by every document that copies it; saving copies
  the range out (decrypting if needed) without decoding it.
- **Copying pages** copies everything they reach once per source document
  (across calls too), drops /Parent, and drops links to pages not copied.
- **Drawing** wraps the page's content in `q`/`Q` once, then appends to
  one overlay stream per page; resources are copied on write, so pages
  that share a resource dictionary are not changed together.
- **Saving** rebuilds the page tree (64 kids a node), walks from the
  catalog and the information dictionary, renumbers in that order, and
  writes only what it reached: removed pages (even when an outline still
  points at them), replaced metadata and garbage are gone. Objects go
  into Flate object streams of 200 with a cross-reference stream; streams
  stored unfiltered are deflated. The /ID keeps the source's first half.
  The same document saved twice gives the same bytes.
- **Encryption** for writing is AES-256, revision 6, with salts, key and
  IVs from an AES-CTR generator seeded by the caller (the browser's
  `crypto.getRandomValues`).

## Tests and numbers

`cargo test -p limetools-pdf`: unit tests (crypto vectors, serialiser
round trips through Sublime's parser, SVG paths, AFM metrics, an AES-256
round trip with both passwords, geometry, inline images, ToUnicode maps,
resampling and predictors, JPEG transcoding: baseline, progressive 4:2:0
with restart markers, and every JPEG in the corpus to identical pixels),
the corpus tests, and the redaction fixtures (`tests/redaction.rs`, PDFs
written by hand: kerned `TJ` in two fonts, `'` and `"` with word and
character spacing, a rotated page with turned text, a form placed twice
and redacted at one placement, inline and XObject images blanked under
the box only (the original not written), a Type3 font, annotations with
text, a JBIG2 image that asks for flattening). Each checks that the text
is gone from the extractor and from the uncompressed bytes and that what
was outside the box did not move.

**Content corpus** (`tests/content_corpus.rs`): on all 1,616 corpus files
that open, the text of 4,870 pages is extracted, a box over the middle
third of the first three pages of each is redacted (1,959 pages, 54,402
glyphs) and checked (no glyph the extractor saw under the box is left),
and the file is compressed lossless and at the strongest preset; all of it
saves and reopens with its pages, no panic. 187 pages are left for
flattening, by reason: JBIG2 images under the box (102, most from the
JBIG2 test suites), CCITT fax (14), JPEG 2000 (8), damaged image data
(12), missing fonts (8), patterns holding text (7), forms (3), inexact
font metrics (2). Lossless compression takes the corpus from 43.6 MB to
31.2 MB.

**Redaction, checked three ways** (`bench/pdf/redact.mjs`: pdftotext, a
raw grep of everything `qpdf --qdf` decompresses, the module's own
extractor; node 26):

| file | terms | matches | glyphs removed | time | left in pdftotext / raw / ours | other words still text |
|---|---|--:|--:|--:|--:|--:|
| tracemonkey.pdf (14 pages) | trace, Mozilla, JavaScript | 465 | 2,568 | 157 ms | 0 / 0 / 0 | 7,827 of 7,828 |
| TAMReview.pdf (23 pages) | Technology, Chuttur, Davis | 17 | 139 | 50 ms | 0 / 0 / 0 | 4,548 of 4,548 |

The rasterising redaction this replaces (render the page, paint the box,
store a JPEG) took 70 to 80 ms a page in Firefox and left no selectable
text on any page it touched.

**Compression** (`bench/pdf/compress.mjs`, node 26, median of three):
against the rasterising compressor LimeKit used before (every page
rendered at the preset's DPI as one JPEG; Ghostscript's renderer stands in
for pdf.js here), Ghostscript 10 pdfwrite and qpdf 12. `scan` is
tracemonkey rendered at 200 dpi as JPEG quality 85, one image a page.

| file | original | lossless | light | balanced | strong | raster light / balanced / strong | gs /ebook | gs /screen | qpdf |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| tracemonkey.pdf | 992 KB | 786 KB | 736 KB | 731 KB | 722 KB | 6,523 / 3,605 / 2,026 KB | 686 KB | 666 KB | 848 KB |
| TAMReview.pdf | 659 KB | 518 KB | 518 KB | 518 KB | 518 KB | 6,951 / 3,937 / 2,290 KB | 696 KB | 383 KB | 614 KB |
| scan (14 pages) | 10,582 KB | 10,008 KB | 5,862 KB | 3,175 KB | 1,705 KB | 6,726 / 3,840 / 2,205 KB | 10,587 KB | 1,485 KB | 10,583 KB |

Times: 120 to 180 ms for the text files, 0.5 s (lossless) to 2 s for
the scan; the rasteriser 0.5 to 1.1 s, Ghostscript 0.2 to 1 s, qpdf 10 to
100 ms. Text files keep their text and get 20 to 27% smaller where the
rasteriser made them two to ten times larger; scans come out 13 to 23%
smaller than the rasteriser's at the same DPI and quality. Ghostscript
wins on text-heavy files by re-encoding Type1 fonts as CFF (a next step
here) and at `/screen` by going to 72 dpi.

**Corpus** (`scripts/pdf-corpus.sh` fetches 1,679 PDFs under 400 KB from
the pdf.js and qpdf test suites, pinned by commit, into
`target/pdf-corpus`; never committed): every file opens or is refused
cleanly (no panic), and everything opened saves and reopens with the same
pages, boxes and rotations, with object streams, with a classic table, and
through AES-256. Today: 1,624 round-trip, 29 are refused (fuzzed files
qpdf also refuses, with one exception), 26 are encrypted with passwords
the test does not know. 3.5 s for all of it.

**Outside checks** (`bench/pdf/check.py`, needs qpdf and poppler): every
output passes `qpdf --check` unless the input already fails it (a damaged
stream copied as it is), and `pdftotext` extracts the same text and
`pdfinfo` counts the same pages as on the original. Of the 1,615 files
saved, 1,599 match; most of the rest are files poppler reads worse than
the repaired output (more text comes out of ours).

**Speed** against pdf-lib 1.17.1 (`bench/pdf/bench.mjs` under node,
`bench.html`'s suite in headless Firefox 162), median of runs on an
i7-13700K:

| task | ours, node | pdf-lib, node | ours, Firefox | pdf-lib, Firefox |
|---|--:|--:|--:|--:|
| open + save xbase14 (300 pages, 3.3 MB) | 14 ms | 900 ms | 29 ms | 3,225 ms |
| open + save dphoto (42.7 MB photo) | 26 ms | 827 ms | 43 ms | 1,459 ms |
| open + save xstory (239 pages) | 20 ms | 29 ms | 22 ms | 85 ms |
| open + save xgs (239 pages) | 1.6 ms | 34 ms | 3 ms | 97 ms |
| merge the three, 778 pages | 42 ms | 1,002 ms | 45 ms | 3,388 ms |
| stamp 300 pages | 21 ms | 1,398 ms | 41 ms | 3,752 ms |
| create 300 pages of text | 23 ms | 257 ms | 24 ms | 236 ms |

Output is smaller than pdf-lib's or equal on every file (xstory 0.25 MB
against 3.0 MB: garbage dropped and content deflated).

## Size

Two builds (feature `full`, the default, and without it): the core,
516 KB, 214 KB gzipped, 177.5 KB with brotli (0.2.1: 450, 190, 158.5; the
rest is `carry`), for everything that does not read page content; and the
full build, 958 KB, 379 KB gzipped, 304 KB with brotli. Without
`full` the content interpreter, the font model, redaction, scrubbing,
compression and the JPEG codec are not compiled: the core decodes no
images (a JPEG is embedded as it is, `jpeg_info` reads its header) and
needs no codec. LimeKit's Merge, Split, Rotate and the other page tools
load the core; Redact and Compress the full build.

0.2.0: 762 KB, 311 KB gzipped, 253 KB with brotli. 0.1.0 was 450 KB, 159 KB with brotli. The
interpreter, fonts, redaction and compression are about 120 KB of code;
Sublime's JPEG decoder and encoder about 85 KB (its encoder's
multi-threaded banding is compiled in, unused in a browser); the Adobe
Glyph List and encodings 25 KB of data. Sublime's Japanese tables (230 KB
of source) are not linked: CJK text without a ToUnicode map reads as
nothing. `opt-level = "z"` saved 2.5 KB with brotli and cost 25 to 60% of
the speed in 0.1, so the workspace's `"s"` stays.

## Not yet (roadmap)

- Decoders for CCITT fax and JBIG2 images, so scanned pages under a box
  are blanked rather than flattened (the corpus's main reason).
- Compression: Type1 to CFF and font subsetting of embedded fonts (where
  Ghostscript is ahead on text-heavy files), JPEG re-quantisation in the
  DCT domain (smaller JPEGs without decoding), 1-bit images to CCITT G4.
- Redaction: removing glyphs from embedded font subsets (MuPDF does not
  either), Japanese text without a ToUnicode map.
- Incremental saves (a filled form that keeps its signatures),
  linearisation, new form fields, shaping for Arabic, Hebrew and Indic
  text in fields, annotations beyond copying.
- Sublime's parser refuses a few damaged files pdf.js opens (a page
  dictionary with a stray parenthesis is now caught by the lenient retry;
  others remain): reported to Sublime.
