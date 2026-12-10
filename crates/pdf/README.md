# limetools-pdf

PDF editing for LimeKit's PDF tools: open (damaged files repaired,
cross-reference and object streams, incremental updates, RC4 and AES
encryption), page operations (copy across documents, reorder, rotate,
delete, insert, boxes), drawing (standard 14 fonts, embedded TrueType and
OpenType subsets, JPEG and PNG, shapes and SVG paths with opacity and blend
modes), metadata (Info and XMP), and saving as a compact, deterministic
full rewrite with object streams, optionally AES-256 encrypted. The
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
  encoding tables.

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
round trip with both passwords) and the corpus test.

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

450 KB, 159 KB with brotli, against pdf-lib's 166 KB (161.6 KB with
pako as LimeKit bundles it), which has no encryption, no object streams
and no Unicode text. Where the bytes go: the font subsetters (Sublime's
TrueType and CFF, about 45 KB of code), PNG decoding (26 KB), crypto
(23 KB), inflate and deflate (33 KB). `opt-level = "z"` saved 2.5 KB with
brotli and cost 25 to 60% of the speed, so the workspace's `"s"` stays.

## Not yet (roadmap)

- True redaction in content streams (removing text and image pixels
  under a box) and recompression/downsampling of images: 0.2.
- Incremental saves, linearisation, forms, annotations beyond copying.
- Sublime's parser refuses a few damaged files pdf.js opens (a page
  dictionary with a stray parenthesis is now caught by the lenient retry;
  others remain): reported to Sublime.
