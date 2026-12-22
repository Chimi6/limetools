// limetools table: the JavaScript side of the module's contract.
// No bundler and no dependencies; an ES module that works in a page, a
// worker, or node.
//
//   import { load } from "./table.js";
//   const tables = await load(new URL("./table.wasm", import.meta.url));
//
//   const how = tables.sniff(firstBytes, false);
//   const reader = tables.readCsv({ separator: how.separator, header: how.header, skip: how.skip });
//   reader.feed(piece, last);                       // as many as there are
//   const table = reader.finish();
//   const sorted = tables.run(tables.sort(table, [{ col: 2, desc: true }]));
//
// Long work is a Job: call `step()` until it is true, doing whatever else is
// due in between, then `result()`. `tables.run(job)` does that in one go.
//
// Memory: tables share columns, so keeping many costs little, but each must
// be freed (`free()`). When the module runs out, the call throws a
// TableError with code "no-memory"; if `tables.dead` is then true the module
// is gone, with every table in it: load it again.
//
// A view of the module's memory (window, writer pieces) is good until the
// next call.

const CODES = ["", "bad-handle", "bad-options", "bad-program", "too-large", "no-memory"];
const KINDS = ["text", "number", "date", "datetime", "bool"];
const ORDERS = ["ymd", "dmy", "mdy", "excel1900", "excel1904"];
const KEEP = ["left", "inner", "unmatched", "full"];
const PARTS = ["all", "year", "quarter", "month", "week", "day"];
/** What `group` can work out: rows, filled cells, …, cells the type can't read. */
export const FIGURES = ["rows", "filled", "sum", "average", "least", "most", "different", "unread"];
const ALL = 0xffffffff;

/** Flags in a window's cell heads; the length is in the bits below. */
export const CELL = { missing: 0x80000000, problem: 0x40000000, cut: 0x20000000, length: 0x1fffffff };
/** What a typed window's cell is, in the top byte of its head. */
export const TYPED = ["blank", "text", "number", "date", "datetime", "bool", "problem"];
/** The most bytes one `feed` takes in a step. */
export const PIECE = 2 << 20;

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });

export class TableError extends Error {
  constructor(code, message) {
    super(message ?? code);
    this.name = "TableError";
    this.code = code;
  }
}

/** `source` is a URL, a Response, an ArrayBuffer, or a Uint8Array of `table.wasm`. */
export async function load(source) {
  let bytes = source;
  if (!(source instanceof Uint8Array || source instanceof ArrayBuffer)) {
    const response = source instanceof Response ? source : await fetch(source);
    if (!response.ok) throw new Error(`could not load table.wasm: ${response.status} ${response.statusText}`);
    bytes = await response.arrayBuffer();
  }
  const { instance } = await WebAssembly.instantiate(bytes, {});
  return new TableModule(instance);
}

/** Options as the module reads them (crates/table/src/wire.rs). */
class Wire {
  constructor(size = 256) {
    this.b = new Uint8Array(size);
    this.v = new DataView(this.b.buffer);
    this.n = 0;
  }
  room(n) {
    if (this.n + n <= this.b.length) return;
    const b = new Uint8Array(Math.max(this.b.length * 2, this.n + n));
    b.set(this.b.subarray(0, this.n));
    this.b = b;
    this.v = new DataView(b.buffer);
  }
  u8(x) { this.room(1); this.b[this.n++] = Number(x); return this; }
  u16(x) { this.room(2); this.v.setUint16(this.n, x, true); this.n += 2; return this; }
  u32(x) { this.room(4); this.v.setUint32(this.n, x, true); this.n += 4; return this; }
  u64(x) { this.room(8); this.v.setBigUint64(this.n, x, true); this.n += 8; return this; }
  /** Text (as UTF-8) or bytes behind their length. */
  text(s) {
    const b = typeof s === "string" ? encoder.encode(s) : s;
    this.u32(b.length);
    this.room(b.length);
    this.b.set(b, this.n);
    this.n += b.length;
    return this;
  }
  list(l) { this.u32(l.length); for (const s of l) this.text(s); return this; }
  u32s(l) { this.u32(l.length); this.room(l.length * 4); for (const x of l) this.u32(x); return this; }
  pairs(l) { this.u32(l.length); for (const [a, b] of l) this.u32(a).u32(b); return this; }
  like(...l) { for (const x of l) this.u8((x.loose ? 1 : 0) | (x.numbers ? 2 : 0)); return this; }
  done() { return this.b.subarray(0, this.n); }
}

function byte(c) {
  if (c === undefined || c === null || c === "") return 0;
  return typeof c === "number" ? c : c.charCodeAt(0);
}

function months(w, names) {
  const list = Object.entries(names ?? {});
  w.list(list.map(([n]) => n));
  for (const [, m] of list) w.u8(m);
}

/** A condition as the filter's program. Building blocks for the host. */
export class Program {
  constructor() { this.w = new Wire(); }
  /** The last `n` conditions, all or any of them. */
  all(n) { this.w.u8(1).u32(n); return this; }
  any(n) { this.w.u8(2).u32(n); return this; }
  not() { this.w.u8(3); return this; }
  /** `test`: "contains", "starts", "ends" or "equals". */
  text(col, test, what, matchCase = false) {
    const k = ["contains", "starts", "ends", "equals"].indexOf(test);
    if (k < 0) throw new TableError("bad-program", `no test ${test}`);
    this.w.u8(4).u32(col).u8(k).u8(matchCase).text(what);
    return this;
  }
  oneOf(col, values, blank = false) { this.w.u8(5).u32(col).u8(blank).list(values); return this; }
  /** Bounds as a plain number, an ISO date, or an ISO date and time. */
  between(col, from, to) {
    this.w.u8(6).u32(col).u8((from != null ? 1 : 0) | (to != null ? 2 : 0));
    if (from != null) this.w.text(from);
    if (to != null) this.w.text(to);
    return this;
  }
  blank(col) { this.w.u8(7).u32(col); return this; }
  problem(col) { this.w.u8(8).u32(col); return this; }
  done() { return this.w.done(); }
}

export class TableModule {
  constructor(instance) {
    this.e = instance.exports;
    /** The module trapped: nothing in it can be used any more. */
    this.dead = false;
    /** Cells or rows the last finished job or edit changed. */
    this.changed = 0;
  }

  get version() {
    const at = this.e.version_ptr() >>> 0;
    return decoder.decode(new Uint8Array(this.e.memory.buffer, at, this.e.version_len()));
  }

  memory() { return { used: this.e.used() >>> 0, total: this.e.memory.buffer.byteLength }; }

  /** Refuse to use more than this many bytes. */
  limit(bytes) { this.e.set_limit(Math.min(bytes, ALL)); }

  /** Calls an export; a negative answer or a trap throws. */
  call(name, ...args) {
    if (this.dead) throw new TableError("bad-handle", "the table module has stopped");
    let r;
    try {
      r = this.e[name](...args);
    } catch (error) {
      this.dead = true;
      const memory = this.e.refused() === 1 || /memory/i.test(String(error));
      throw new TableError(memory ? "no-memory" : "bad-options", `the table module stopped: ${error}`);
    }
    if (r < 0) throw new TableError(CODES[-r] ?? "bad-options", `${name}: ${CODES[-r]}`);
    return r;
  }

  /** The input buffer, `n` bytes of it, to write into. */
  input(n) {
    if (this.dead) throw new TableError("bad-handle", "the table module has stopped");
    const at = this.e.input(n) >>> 0;
    if (at === 0) throw new TableError("no-memory");
    // Asked for after the call: growing memory detaches older views.
    return new Uint8Array(this.e.memory.buffer, at, n);
  }

  put(bytes) { this.input(bytes.length).set(bytes); return bytes.length; }

  output() { return new Uint8Array(this.e.memory.buffer, this.e.output_ptr() >>> 0, this.e.output_len() >>> 0); }

  json() { return JSON.parse(decoder.decode(this.output())); }

  /** How a CSV is written, from its first bytes; `whole` when that is all of it. */
  sniff(bytes, whole) {
    this.call("sniff", this.put(bytes), whole ? 1 : 0);
    const s = this.json();
    s.separator = String.fromCharCode(s.separator);
    return s;
  }

  readCsv(o = {}) {
    const flags = (o.cr ? 1 : 0) | (o.header === false ? 0 : 2);
    const quote = o.quote === undefined ? 34 : byte(o.quote);
    const h = this.call("reader_new", byte(o.separator ?? ","), quote, flags, o.skip ?? 0, Math.min(o.maxRows ?? ALL, ALL));
    return new Reader(this, h);
  }

  job(kind, table, w = new Wire(8)) {
    const len = this.put(w.done());
    return new Job(this, this.call("job_new", kind, table.handle(), len));
  }

  /** Steps a job to its end. */
  run(job) {
    try {
      while (!job.step());
    } catch (error) {
      job.cancel();
      throw error;
    }
    return job.result();
  }

  /** The table with column `col` read as `as`; `changed` counts its problem cells. */
  readAs(table, col, as) {
    const kind = KINDS.indexOf(as.kind);
    const order = ORDERS.indexOf(as.order ?? "ymd");
    if (kind < 0 || order < 0) throw new TableError("bad-options", "no such type");
    const w = new Wire().u32(col).u8(kind).u8(byte(as.mark ?? ".")).u8(byte(as.group)).u8(order);
    w.u16(as.offset == null ? 0x7fff : as.offset & 0xffff);
    w.list(as.blanks ?? []).list(as.yes ?? []).list(as.no ?? []);
    months(w, as.months);
    return this.job(1, table, w);
  }

  /** What a column can be read as; every row counts. */
  guess(table, col, o = {}) {
    const w = new Wire().u32(col).u8(!!o.comma).u8(!!o.monthFirst);
    months(w, o.months);
    w.list(o.blanks ?? []).list((o.pairs ?? []).map((p) => p[0])).list((o.pairs ?? []).map((p) => p[1]));
    const job = this.job(2, table, w);
    job.then = (g) => ({
      ...g,
      mark: String.fromCharCode(g.mark),
      group: g.group ? String.fromCharCode(g.group) : "",
      look: { ...g.look, sep: g.look.sep ? String.fromCharCode(g.look.sep) : "" },
    });
    return job;
  }

  /** The rows a Program passes; `changed` counts those left out. */
  filter(table, program) { return this.job(3, table, new Wire().text(program instanceof Program ? program.done() : program)); }

  /**
   * Stable, blanks last. A key's `weights` ([text, [[letter, accent, case],
   * ...]] for each character of the column) sort text by language; without
   * them it sorts by its bytes.
   */
  sort(table, keys) {
    const w = new Wire(4096).u32(keys.length);
    for (const k of keys) {
      w.u32(k.col).u8(!!k.desc).u8(!!k.weights);
      if (!k.weights) continue;
      w.u32(k.weights.length);
      for (const [text, list] of k.weights) {
        w.text(text).u32(list.length);
        for (const x of list) w.u32(x[0]).u32(x[1]).u32(x[2]);
      }
    }
    return this.job(4, table, w);
  }

  /** A column's different characters, each with its combining marks. */
  characters(table, col) { return this.job(15, table, new Wire().u32(col)); }

  /** Its different values; with `limit`, only the commonest. */
  distinct(table, col, o = {}) { return this.job(5, table, new Wire().u32(col).u32(o.limit ?? ALL)); }

  /** A new text for every value of `distinct` (made without a limit). */
  mapDistinct(table, col, distinct, values) { return this.job(6, table, new Wire(1 << 16).u32(col).u32(distinct.handle()).list(values)); }

  dedupe(table, cols, o = {}) { return this.job(7, table, new Wire().u8(!!o.last).u8(!!o.loose).u32s(cols)); }

  replace(table, cols, find, to, o = {}) {
    return this.job(8, table, new Wire().u8(!!o.whole).u8(!!o.matchCase).u32s(cols).text(find).text(to));
  }

  trim(table, cols, inner = false) { return this.job(9, table, new Wire().u8(inner).u32s(cols)); }

  /** New columns at the end: cut at a text (`by`) or after characters (`at`). */
  split(table, col, o) {
    const w = new Wire().u32(col).u32(o.max);
    if (o.at) w.u8(1).u32s(o.at);
    else w.u8(0).text(o.by);
    return this.job(10, table, w);
  }

  /** One new column at the end. */
  merge(table, cols, o = {}) { return this.job(11, table, new Wire().u8(!!o.skipBlank).u32s(cols).text(o.separator ?? "")); }

  /** Blank cells become `value`, or the cell above when it is null. */
  fill(table, cols, value) { return this.job(12, table, new Wire().u8(value === null).u32s(cols).text(value ?? "")); }

  /** Counts, sum, mean, smallest and largest, over some rows and columns. */
  stats(table, cols, from = 0, n = ALL) {
    return this.job(13, table, new Wire().u32(from).u32(n).u32s(Array.isArray(cols) ? cols : [cols]));
  }

  /** The next cell with this text, from a cell on and round the end; its `col` is a place in `cols`. */
  find(table, cols, text, o = {}) {
    return this.job(14, table, new Wire().u8(!!o.back).u32(o.row ?? 0).u32(o.col ?? 0).u32s(cols).text(text));
  }

  /** How many cells a spreadsheet could take for formulas in a CSV. */
  formulas(table) { return this.job(16, table); }

  /**
   * What a join would do, before it is done: `{ rows, matched, blank, pairs,
   * repeats, most, unmet, repeatAt, missAt, others }`. `on`: pairs of
   * columns, here and there; `like`: `{ loose, numbers }`; `others`: other
   * ways to compare, each answered with how many more rows it would match
   * and the places of some.
   */
  joinCheck(table, other, on, like = {}, others = []) {
    return this.job(17, table, new Wire().u32(other.handle()).pairs(on).u32(1 + others.length).like(like, ...others));
  }

  /**
   * Columns `take` of `other`, at the end, for the rows that match. `keep`:
   * "left", "inner", "unmatched" or "full"; `all`: a row for each match, not
   * only the first; past `most` rows it is refused ("too-large").
   */
  join(table, other, on, o = {}) {
    const keep = KEEP.indexOf(o.keep ?? "left");
    if (keep < 0) throw new TableError("bad-options", `cannot keep ${o.keep}`);
    const w = new Wire().u32(other.handle()).pairs(on).like(o).u8(keep).u8(!!o.all).u32(Math.min(o.most ?? ALL, ALL)).u32s(o.take ?? []);
    return this.job(18, table, w);
  }

  /**
   * Other tables' rows under this one's, whose rows keep their ids. `under`:
   * `{ table, from, label }`, `from` naming its column for each of the
   * result's (null for none); `extra`: how many new columns those have;
   * `label`: what a last column says of the rows here.
   */
  stack(table, under, o = {}) {
    const w = new Wire().u32(o.extra ?? 0).u8(o.label != null);
    if (o.label != null) w.text(o.label);
    w.u32(under.length);
    for (const u of under) w.u32(u.table.handle()).text(u.label ?? "").u32s(u.from.map((c) => (c == null ? 0 : c + 1)));
    return this.job(19, table, w);
  }

  /**
   * One row for each different key. `by` and `across`: `{ col, part }`,
   * where `part` of a date is "year", "quarter", "month", "week" or "day";
   * `make`: `{ fn, col }`, one of FIGURES. Keys come in the order they
   * appear. With `across` each figure has a column for each of its values,
   * and with `total` one over all. `loose`: keys that differ only in case
   * and outer spaces are one.
   */
  group(table, o) {
    const key = (k) => {
      const p = PARTS.indexOf(k.part ?? "all");
      if (p < 0) throw new TableError("bad-options", `no part ${k.part}`);
      w.u32(k.col).u8(p);
    };
    const w = new Wire().u32(o.by.length);
    o.by.forEach(key);
    w.u8(!!o.across);
    if (o.across) key(o.across);
    w.u8(!!o.total).u32(o.make.length);
    for (const m of o.make) {
      const f = FIGURES.indexOf(m.fn);
      if (f < 0) throw new TableError("bad-options", `no figure ${m.fn}`);
      w.u8(f).u32(m.col ?? 0);
    }
    w.u8(!!o.loose);
    return this.job(20, table, w);
  }

  /** These columns, in this order. */
  pick(table, cols) { return new Table(this, this.call("table_pick", table.handle(), this.put(new Wire().u32s(cols).done()))); }

  slice(table, from, n) { return new Table(this, this.call("table_slice", table.handle(), from, n)); }

  /** Cells to correct: `{ row (an id), col, was (a bigint hash), text (or null) }`; `changed` counts those whose old text matched. */
  setCells(table, cells) {
    const w = new Wire(4096).u32(cells.length);
    for (const c of cells) w.u32(c.row).u32(c.col).u64(c.was).u8(c.text !== null).text(c.text ?? "");
    return this.made("set_cells", table, w);
  }

  dropRows(table, ids) { return this.made("drop_rows", table, new Wire(4 + ids.length * 4).u32s(ids)); }

  made(name, table, w) {
    const h = this.call(name, table.handle(), this.put(w.done()));
    this.changed = this.e.changed();
    return new Table(this, h);
  }

  /** The hashes of cells `[id, col]`, as `setCells` wants them. */
  cellHashes(table, cells) {
    this.call("cell_hashes", table.handle(), this.put(new Wire().u32s(cells.flat()).done()));
    return Array.from(new BigUint64Array(this.output().slice().buffer));
  }

  /** One hash over whole rows. */
  rowsHash(table, ids) {
    this.call("rows_hash", table.handle(), this.put(new Wire(4 + ids.length * 4).u32s(ids).done()));
    return new BigUint64Array(this.output().slice().buffer)[0];
  }

  /** Rows for the screen: a `u32` head (CELL) and UTF-8 for each cell. A view. */
  window(table, cols, from, n, maxBytes = 300) {
    this.call("window", table.handle(), from, n, Math.max(1, maxBytes), this.put(new Wire().u32s(cols).done()));
    return this.output();
  }

  /** Rows for a typed writer: a head of kind (TYPED) and length, then the canonical form. A view. */
  typed(table, cols, from, n) {
    this.call("window", table.handle(), from, n, 0, this.put(new Wire().u32s(cols).done()));
    return this.output();
  }

  writeCsv(table, o = {}) {
    const flags = (o.quoteAll ? 1 : 0) | (o.bom ? 2 : 0) | (o.crlf ? 4 : 0) | (o.endAtEnd === false ? 0 : 8) | (o.guard ? 16 : 0) | (o.header ? 32 : 0);
    const w = new Wire().u8(byte(o.separator ?? ",")).u8(flags);
    if (o.header) {
      w.u32(o.header.length);
      for (const n of o.header) w.u8(n !== null).text(n ?? "");
    }
    return new Writer(this, this.call("writer_new", 0, table.handle(), this.put(w.done())));
  }

  /**
   * The rows of an Excel worksheet as XML, the header first. `dates`: a cell
   * style for each column's dates; number formats take the styles from
   * `firstStyle` on, and are listed by the writer's `sheet` at the end.
   */
  writeSheet(table, o) {
    const w = new Wire().list(o.names).u32s(o.dates).u32(o.firstStyle);
    return new Writer(this, this.call("writer_new", 2, table.handle(), this.put(w.done())));
  }

  writeJson(table, o) {
    return new Writer(this, this.call("writer_new", 1, table.handle(), this.put(new Wire().u8(!!o.lines).list(o.keys).done())));
  }
}

class Handle {
  constructor(m, h) { this.m = m; this.h = h; }
  handle() {
    if (!this.h) throw new TableError("bad-handle", "used after it was freed");
    return this.h;
  }
  free() {
    if (this.h && !this.m.dead) this.m.call("release", this.h);
    this.h = 0;
  }
}

export class Table extends Handle {
  constructor(m, h) {
    super(m, h);
    this.rows = m.call("table_size", h, 0);
    this.cols = m.call("table_size", h, 1);
  }
  /** The ids of rows: their places in the file they came from. */
  ids(from, n) {
    this.m.call("table_ids", this.handle(), from, n);
    return new Uint32Array(this.m.output().slice().buffer);
  }
}

export class Reader extends Handle {
  /** Up to `n` (at most PIECE) bytes of the module's own buffer to write into; then `commit`. */
  input(n) { return this.m.input(Math.min(n, PIECE)); }
  commit(n, last) { this.m.call("reader_feed", this.handle(), n, last ? 1 : 0); }
  feed(bytes, last) {
    for (let i = 0; i < bytes.length || i === 0; i += PIECE) {
      const part = bytes.subarray(i, i + PIECE);
      this.m.put(part);
      this.commit(part.length, last && i + PIECE >= bytes.length);
    }
  }
  get rows() { return this.m.call("reader_rows", this.handle()); }
  get notes() { this.m.call("reader_notes", this.handle()); return this.m.json(); }
  /** The header as it was: a text, or null where there was nothing. */
  get names() {
    const n = this.m.call("reader_names", this.handle());
    const b = this.m.output();
    const v = new DataView(b.buffer, b.byteOffset, b.length);
    const out = [];
    for (let i = 0, at = 0; i < n; i++) {
      const len = v.getUint32(at, true);
      at += 4;
      if (len === ALL) { out.push(null); continue; }
      out.push(decoder.decode(b.subarray(at, at + len)));
      at += len;
    }
    return out;
  }
  /** What has been read so far, in whole chunks of 65,536 rows. */
  partial() { return new Table(this.m, this.m.call("reader_table", this.handle())); }
  /** The whole table, once the last piece is in; frees the reader. */
  finish() { const t = this.partial(); this.free(); return t; }
}

export class Job extends Handle {
  /** Does one piece of the work; true when it was the last. */
  step() { return this.m.call("job_step", this.handle()) === 1; }
  progress() { return this.h && !this.m.dead ? this.m.e.job_progress(this.h) : 1; }
  /** A Table, a Distinct, or a plain object. Frees the job. */
  result() {
    const r = this.m.call("job_finish", this.handle());
    this.h = 0;
    this.m.changed = this.changed = this.m.e.changed();
    if (r === 0) { const j = this.m.json(); return this.then ? this.then(j) : j; }
    return this.m.e.distinct_size(r, 0) < 0 ? new Table(this.m, r) : new Distinct(this.m, r);
  }
  cancel() { this.free(); }
}

export class Distinct extends Handle {
  constructor(m, h) {
    super(m, h);
    /** Values listed, different values in all, and rows with none. */
    this.listed = m.call("distinct_size", h, 0);
    this.count = m.call("distinct_size", h, 1);
    this.blanks = m.call("distinct_size", h, 2);
  }
  /** `n` values from `from`: `{ values, counts }`. */
  read(from = 0, n = ALL) {
    const k = this.m.call("distinct_read", this.handle(), from, n);
    const b = this.m.output();
    const v = new DataView(b.buffer, b.byteOffset, b.length);
    const values = new Array(k), counts = new Uint32Array(k);
    for (let i = 0, at = 0; i < k; i++) {
      counts[i] = v.getUint32(at, true);
      const len = v.getUint32(at + 4, true);
      values[i] = decoder.decode(b.subarray(at + 8, at + 8 + len));
      at += 8 + len;
    }
    return { values, counts };
  }
}

export class Writer extends Handle {
  /** The next megabyte or so, a view; null after the last. */
  next() { return this.m.call("writer_next", this.handle()) ? this.m.output() : null; }
  progress() { return this.m.e.writer_state(this.handle(), 0); }
  /** For `writeSheet`: `{ formats, longNumbers, earlyDates, offsets, longRow, longCol }`. */
  get sheet() { this.m.call("writer_sheet", this.handle()); return this.m.json(); }
  /** Cells given an apostrophe so far. */
  get guarded() { return this.m.e.writer_state(this.handle(), 1); }
}
