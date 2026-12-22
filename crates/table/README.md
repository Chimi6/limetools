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
- **`join::Check`** counts what a join would do and **`join::Join`** does
  it. Numbers and dates are compared by value, text by its bytes; a blank
  matches nothing. What only looks the same (case, outer spaces, leading
  zeros) is counted and shown by example, and matched only when asked.
  Rows are never multiplied unless `all` is given, and never past a limit.
- **`join::Stack`** puts tables' rows under another's.
- **`group::Group`** works out figures for each key. Sums of exact columns
  are `i128`s and written with the decimals the column has (`349.00` and
  `1.10` make `350.10`); cells the column's type cannot read are left out
  and can be counted beside the figures.
- **`csv::Writer`** writes CSV (byte for byte what was read, when the file
  quoted only where needed or everywhere), JSON with exact numbers, and the
  rows of an Excel worksheet, with number formats that show each number as
  the file did.

## How it is built

- **Chunks of 65,536 rows.** Each column's chunk picks its own form: a
  dictionary when values repeat (two bytes a row; filtering, replacing and
  reading then work once per different value), plain bytes and ends, or
  only the cells that are there. Memory is in proportion to the file even
  for one 16,384-column row among narrow ones.
- **Tables share columns.** Filtering and sorting make a list of row
  numbers, four bytes a row. A step that changes cells shares every chunk
  it did not change.
- **Joins and groups are hash tables** over the smaller question: the other
  table's keys, or the different keys. A join that adds no rows shares every
  column it had and copies only what it brings, values included; one that
  does add rows copies all columns, so a table keeps one list of rows.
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
| read 118 MB | 555 | 828 | 26 |
| guess every column | 134 | 202 | 16 |
| read every typed column | 195 | 222 | 3 |
| sort by number | 38 | 52 | 10 |
| sort by date | 21 | 24 | 4 |
| sort by text, few values | 65 | 158 | 5 |
| sort by text, all different | 960 | 1268 | 14 |
| filter: contains | 190 | 264 | 13 |
| filter: between | 11 | 13 | 1 |
| different cities, counted | 29 | 118 | 2 |
| different emails, counted | 113 | 283 | 12 |
| replace in a column | 41 | 42 | 3 |
| trim a column | 49 | 53 | 4 |
| remove copies by email | 124 | 226 | 13 |
| split emails | 67 | 71 | 5 |
| join two columns | 57 | 132 | 4 |
| fill blanks from above | 51 | 77 | 3 |
| sum | 8 | 10 | 1 |
| join counted three ways, with 100,000 by email (one run) | 378 | | 24 |
| join with 100,000 by email, 3 columns (one run) | 72 | | 4 |
| put a million rows under a million (one run) | 346 | | 3 |
| group by city: rows, sum, average (one run) | 68 | | 4 |
| group by email, 981,025 groups (one run) | 158 | | 9 |
| cities down, 24 months across (one run) | 109 | | 7 |
| 2,000 windows of 60 rows, sorted | 143 | 318 | – |
| write CSV, sorted | 1011 | 1495 | – |

100 MB in use after reading, 143 MB with every type read and a sort kept.
`opt-level` 3 was 22% faster at reading, 13% at writing and slower at
guessing, for 10% more bytes: not taken.

## Known gaps

- Danish and Norwegian *aa* sorts as *å*, but the made-up sequence *aå*
  does not follow the collator's odd order for it.
- A grown join copies every column: 8 bytes a row would do with two row
  lists.
- No threads. A step's fixed parts (starting a sort, a radix pass's end)
  touch every row at once: about 10 ms a million rows.
- Text is folded for comparing (`ß` is not `ss`) by Unicode lower case.

## Credits

RFC 4180 for CSV's quoting; Howard Hinnant's paper on calendar algorithms
for the days-from-civil method; Neumaier's compensated sum; the FNV-1a hash
for what a project keeps of a cell. No code was
taken from another project.
