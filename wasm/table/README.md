# table in the browser

`table.wasm` opens CSV files of millions of rows inside the visitor's
browser, finds out what its columns are, and filters, sorts, cleans, joins,
sums and writes them, without the file leaving the machine. It is 380 KB
(125 KB brotli, 151 KB gzipped), has no dependencies and no JavaScript beyond
`table.js`. What it promises about your data, how it works and how fast it
is are in `crates/table/README.md`.

## Use it

```js
import { load, Program, PIECE } from "./table.js";
const tables = await load(new URL("./table.wasm", import.meta.url));

const head = new Uint8Array(await file.slice(0, 65536).arrayBuffer());
const how = tables.sniff(head, file.size <= 65536);
const reader = tables.readCsv({ separator: how.separator, header: how.header, skip: how.skip, cr: how.cr });
for (let at = 0; at < file.size; at += PIECE) {
  const piece = new Uint8Array(await file.slice(at, at + PIECE).arrayBuffer());
  reader.feed(piece, at + PIECE >= file.size);
}
const names = reader.names, notes = reader.notes;
let table = reader.finish();

const guess = tables.run(tables.guess(table, 3));
if (guess.kind !== "text") table = tables.run(tables.readAs(table, 3, guess));
const dear = tables.run(tables.filter(table, new Program().between(3, "100", null)));
const sorted = tables.run(tables.sort(dear, [{ col: 3, desc: true }]));
```

Do it in a Web Worker. `tables.run(job)` works to the end; to stay
responsive call `job.step()` until it is true and look at your messages in
between. `index.html` is a small complete page.

## API (`table.js`)

- **`load(source)`**: a URL, `Response`, `ArrayBuffer` or `Uint8Array` of
  `table.wasm`. The module: `version`, `memory()`, `limit(bytes)`, `dead`,
  `changed` (cells or rows the last finished step changed).
- **`sniff(bytes, whole)`** → `{ separator, split, cr, crlf, skip, sepLine,
  header, columns, rows }`.
- **`readCsv({ separator, quote, cr, skip, header, maxRows })`** → a
  `Reader`: `feed(bytes, last)`, or `input(n)` and `commit(n, last)` to
  write into the module's memory; `rows`, `names`, `notes`, `partial()`,
  `finish()`, `free()`.
- **Jobs that make a table:** `readAs(t, col, { kind, mark, group, order,
  offset, months, yes, no, blanks })`, `filter(t, program)`, `sort(t, [{
  col, desc, weights }])`, `mapDistinct(t, col, distinct, values)`,
  `dedupe(t, cols, { last, loose })`, `replace(t, cols, find, to, { whole,
  matchCase })`, `trim(t, cols, inner)`, `split(t, col, { by | at, max })`,
  `merge(t, cols, { separator, skipBlank })`, `fill(t, cols, value | null)`.
- **Two tables:** `joinCheck(t, other, [[here, there]], { loose, numbers },
  others)` counts what `join(t, other, on, { loose, numbers, keep, all,
  take, most })` would do; `keep` is `left`, `inner`, `unmatched` or `full`.
  `stack(t, [{ table, from, label }], { extra, label })` puts rows under
  `t`'s.
- **`group(t, { by, across, total, loose, make })`**: `by` and `across` are
  `{ col, part }`, `make` a list of `{ fn, col }` with `fn` one of `FIGURES`.
  Groups come in the order they appear: sort them after.
- **Jobs that answer:** `guess(t, col, { comma, monthFirst, months, blanks,
  pairs })`, `distinct(t, col, { limit })` → a `Distinct` (`count`,
  `blanks`, `read(from, n)`), `characters(t, col)`,
  `stats(t, cols, from, n)`, `find(t, cols, text, { row, col, back })`,
  `formulas(t)`.
- **At once:** `pick(t, cols)`, `slice(t, from, n)`, `setCells(t, cells)`,
  `dropRows(t, ids)`, `cellHashes`, `rowsHash`, `window(t, cols, from, n,
  maxBytes)`, `typed(t, cols, from, n)`; a `Table` has `rows`, `cols` and
  `ids(from, n)`.
- **`writeCsv(t, { separator, quoteAll, bom, crlf, endAtEnd, header,
  guard })`**, **`writeJson(t, { lines, keys })`**,
  **`writeSheet(t, { names, dates, firstStyle })`** (the rows of an Excel
  worksheet; `sheet` then lists its number formats and what went in as
  text) → a `Writer`: `next()`
  gives about a megabyte, or null; `progress()`, `guarded`.
- **`Program`**: conditions as a stack: `text`, `oneOf`, `between`,
  `blank`, `problem`, then `not()`, `all(n)`, `any(n)`.
- **Errors** are `TableError` with a `code`: `bad-handle`, `bad-options`,
  `bad-program`, `too-large`, `no-memory`. Work that goes past `limit` is
  refused when its piece ends, and the module goes on; where memory really
  runs out it stops, `dead` is true, and it must be loaded again.

Everything returned has a `free()`; tables share their columns, so an old
one costs little, but it is never freed by itself. Views (`window`,
`typed`, `next`) are good until the next call.

## Checks

`scripts/check-wasm.sh table` builds it, runs `smoke.mjs` and holds it to
`size-budget`. `bench.mjs file.csv` times it.
