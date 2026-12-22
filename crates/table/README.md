# table

Tables of millions of rows for a browser tool, written from scratch in Rust
for WebAssembly: the engine of LimeKit's Data Studio. No dependencies and no
`unsafe`. The browser module and its JavaScript API are in `wasm/table`.

## The rule

**A cell is the text the file had.** A type is a *reading* of that text,
kept beside it to sort, filter and add up; what is shown and written is the
text, until a step replaces it. So `007`, `1.50` and `03/04/2026` come out
as they went in, whatever they were taken for. A cell its column's type
cannot read is a *problem* cell: it keeps its text, sorts after the values,
and is left out of sums.

## What it does

- **`csv::Reader`** reads CSV as it arrives, in pieces of any size, into
  columns. A quote opens a quoted cell only when it closes right before a
  separator or a line end; any other quote is an ordinary character and is
  counted, so a stray one never swallows the file. Short and long rows,
  blank lines, NULs, mixed line ends and the first byte that is not UTF-8
  are counted, and nothing is dropped. Missing (`a,,b`) and empty
  (`a,"",b`) cells stay different.
- **`csv::sniff`** finds the separator, line ends, title rows and header
  from the first bytes.
- **`guess`** finds the type that fits **every** cell, never a sample.
  Numbers that are more likely codes (leading zeros, over 15 whole digits,
  `1E5`, phone numbers) stay text. When two readings are left that would
  give different values (`1,234`; `03/04/2026`), it says so, to be asked.
- **`read`** turns text into exact decimals (a whole number and one scale
  for the column), doubles where that cannot be, days, or milliseconds of
  the clock reading. Offsets are noted, never applied.
- **`filter`, `sort`, `distinct`, `ops`, `stats`**: the steps. Sorting is
  stable, blanks last both ways; text sorts by weights the host makes from
  the browser's own collator (letters, accents, case; digits as numbers).
- **`csv::Writer`** writes CSV (byte for byte what was read, when the file
  quoted only where needed or everywhere) and JSON with exact numbers.

## How it is built

- **Chunks of 65,536 rows.** Each column's chunk picks its own form: a
  dictionary when values repeat (two bytes a row; filtering, replacing and
  reading then work once per different value), plain bytes and ends, or
  only the cells that are there. Memory is in proportion to the file even
  for one 16,384-column row among narrow ones.
- **Tables share columns.** Filtering and sorting make a list of row
  numbers, four bytes a row. A step that changes cells shares every chunk
  it did not change.
- **Everything long is a `Job`** that does about a chunk at a time, so the
  caller can answer something else in between, show progress, or stop.
- **Sorting** is radix for numbers and dates (11 bits a pass, passes where
  one digit has every row skipped). Text sorts its different values once,
  by 16 bytes of key kept beside each and the rest behind, then sorts the
  rows by rank.

## Tested

Against plain twins on random tables that cross chunks; the CSV reader
against a byte-at-a-time parser of the same rules on 30,000 random files,
each also fed in random pieces; numbers, dates, filter programs and raw
bytes from generators of their own, for panics and for values that read
back differently. `tests/fixtures/readings.tsv` (what a column is read as)
and `collation.tsv` (weights and the order they must give) are the same
files LimeKit tests its side with.

## Speed

`node wasm/table/bench.mjs orders.csv`, node 26, six runs on a busy desktop
(load 20 to 50), so read the best as an upper bound:

| on a million rows (118 MB, 12 columns) | best, ms | worst, ms | longest step, ms |
|---|--:|--:|--:|
| read 118 MB | 634 | 1340 | 27 |
| guess every column | 189 | 366 | 21 |
| read every typed column | 263 | 484 | 5 |
| sort by number | 61 | 159 | 18 |
| sort by date | 26 | 60 | 5 |
| sort by text, few values | 85 | 243 | 6 |
| sort by text, all different | 1550 | 2087 | 27 |
| filter: contains | 248 | 452 | 20 |
| filter: between | 13 | 88 | 1 |
| different cities, counted | 38 | 94 | 3 |
| different emails, counted | 166 | 341 | 23 |
| replace in a column | 46 | 100 | 4 |
| trim a column | 58 | 136 | 5 |
| remove copies by email | 186 | 279 | 22 |
| split emails | 97 | 128 | 8 |
| join two columns | 67 | 114 | 7 |
| fill blanks from above | 56 | 83 | 4 |
| sum | 8 | 18 | 1 |
| 2,000 windows of 60 rows, sorted | 172 | 422 | – |
| write CSV, sorted | 1318 | 3531 | – |

100 MB in use after reading, 143 MB with every type read and a sort kept.
`opt-level` 3 was 22% faster at reading, 13% at writing and slower at
guessing, for 10% more bytes: not taken.

## Known gaps

- Danish and Norwegian *aa* sorts as *å*, but the made-up sequence *aå*
  does not follow the collator's odd order for it.
- No threads. A step's fixed parts (starting a sort, a radix pass's end)
  touch every row at once: about 10 ms a million rows.
- Text is folded for comparing (`ß` is not `ss`) by Unicode lower case.

## Credits

RFC 4180 for CSV's quoting; Howard Hinnant's paper on calendar algorithms
for the days-from-civil method; Neumaier's compensated sum; the FNV-1a hash
for what a project keeps of a cell. No code was
taken from another project.
