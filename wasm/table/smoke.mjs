// Proves the module in the browser's execution model under node: reads,
// guesses, filters, sorts, cleans and writes through table.js, runs out of
// memory politely, and keeps a speed floor.
// Run from the repository root after building for wasm32.
import { readFileSync } from "node:fs";
import { CELL, Program, TYPED, load } from "./table.js";

const wasmPath = process.argv[2] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_table_wasm.wasm", import.meta.url);
const bytes = readFileSync(wasmPath);
const m = await load(bytes);
const failures = [];
const check = (got, want, what) => {
  const [a, b] = [got, want].map((x) => JSON.stringify(x));
  if (a !== b) failures.push(`${what}: ${a}, not ${b}`);
};
const enc = new TextEncoder(), dec = new TextDecoder("utf-8", { ignoreBOM: true });
const cargo = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];
check(m.version, cargo, "version");

/** All cells as strings, null when missing. */
function cells(t) {
  const b = m.window(t, [...Array(t.cols).keys()], 0, t.rows, 1000);
  const v = new DataView(b.buffer, b.byteOffset, b.length);
  const out = [];
  let at = 0;
  for (let r = 0; r < t.rows; r++) {
    const row = [];
    for (let c = 0; c < t.cols; c++) {
      const head = v.getUint32(at, true), len = head & CELL.length;
      row.push(head & CELL.missing ? null : dec.decode(b.subarray(at + 4, at + 4 + len)));
      at += 4 + len;
    }
    out.push(row);
  }
  return out;
}
const written = (w) => { let s = ""; for (let p; (p = w.next());) s += dec.decode(p); w.free(); return s; };
const threw = (f, code) => { try { f(); failures.push(`expected ${code}`); } catch (e) { check(e.code, code, String(e)); } };

const file = "\ufeffid;name;date;amount;note\r\n007;Åsa;03/04/2026;1.234,50;\r\n008;bo;31/12/2025;-5,00;\"a;\"\"b\"\"\"\r\n009;Åsa;01/01/2026;N/A;\"\"\r\n";
const how = m.sniff(enc.encode(file), true);
check([how.separator, how.header, how.skip, how.columns, how.crlf], [";", true, 0, 5, true], "sniff");
const reader = m.readCsv({ separator: how.separator, header: how.header });
for (const b of enc.encode(file)) reader.feed(Uint8Array.of(b), false);
reader.feed(new Uint8Array(0), true);
check(reader.names, ["id", "name", "date", "amount", "note"], "names");
const notes = reader.notes;
check([notes.bom, notes.crlf, notes.shortRows, notes.badUtf8], [true, 4, 0, -1], "notes");
const t = reader.finish();
check(cells(t)[1], ["008", "bo", "31/12/2025", "-5,00", 'a;"b"'], "cells");
check([cells(t)[0][4], cells(t)[2][4]], [null, ""], "missing and empty");
check(written(m.writeCsv(t, { separator: ";", bom: true, crlf: true, header: ["id", "name", "date", "amount", "note"] })), file, "round trip");

const blanks = ["N/A", "-"];
const guesses = [0, 1, 2, 3].map((c) => m.run(m.guess(t, c, { blanks })));
check(guesses.map((g) => g.kind), ["text", "text", "date", "number"], "kinds");
check([guesses[0].why, guesses[2].order, guesses[3].mark, guesses[3].group, guesses[3].blanks], ["codes", "dmy", ",", ".", [["N/A", 1]]], "guesses");
let typed = m.run(m.readAs(t, 3, { kind: "number", mark: ",", group: ".", blanks }));
typed = m.run(m.readAs(typed, 2, { kind: "date", order: "dmy" }));
check(m.changed, 0, "problems");
check(cells(m.run(m.sort(typed, [{ col: 3, desc: true }]))).map((r) => r[0]), ["007", "008", "009"], "sort by number");
check(cells(m.run(m.sort(typed, [{ col: 2 }]))).map((r) => r[0]), ["008", "009", "007"], "sort by date");
const stats = m.run(m.stats(typed, 3));
check([stats.sum, stats.mean, stats.filled, stats.missing], ["1229.5", "614.75", 2, 1], "stats");
const f = m.run(m.filter(typed, new Program().between(2, "2026-01-01", null).text(1, "contains", "ÅS").all(2)));
check([cells(f).map((r) => r[0]), m.changed], [["007", "009"], 1], "filter");
const d = m.run(m.distinct(t, 1));
check([d.count, d.read().values, [...d.read().counts]], [2, ["Åsa", "bo"], [2, 1]], "distinct");
check(cells(m.run(m.mapDistinct(t, 1, d, ["X", "bo"]))).map((r) => r[1]), ["X", "bo", "X"], "map");
check(m.changed, 2, "map's count");
check(m.run(m.dedupe(t, [1])).rows, 2, "dedupe");
check(cells(m.run(m.split(t, 2, { by: "/", max: 3 })))[0].slice(5), ["03", "04", "2026"], "split");
check(cells(m.run(m.merge(t, [0, 1], { separator: "-" })))[0][5], "007-Åsa", "merge");
check(cells(m.run(m.fill(t, [4], null))).map((r) => r[4]), [null, 'a;"b"', 'a;"b"'], "fill down");
check(cells(m.run(m.replace(t, [1], "ås", "Li"))).map((r) => r[1]), ["Lia", "bo", "Lia"], "replace");
check(m.run(m.find(t, [0, 1], "BO")), { row: 1, col: 1 }, "find");
check(m.run(m.characters(t, 1)), ["a", "b", "o", "s", "Å"], "characters");
const [was] = m.cellHashes(t, [[1, 1]]);
const edited = m.setCells(t, [{ row: 1, col: 1, was, text: "Bo" }, { row: 0, col: 1, was, text: "no" }]);
check([cells(edited).map((r) => r[1]), m.changed], [["Åsa", "Bo", "Åsa"], 1], "edits");
check(cells(m.dropRows(t, [0, 2])).map((r) => r[0]), ["008"], "drop rows");
check([...m.run(m.sort(t, [{ col: 0, desc: true }])).ids(0, 9)], [2, 1, 0], "ids");
check(cells(m.pick(t, [1, 0]))[1], ["bo", "008"], "pick");
check(written(m.writeJson(m.pick(typed, [0, 2, 3]), { lines: true, keys: ["i", "d", "n"] })).split("\n")[0], '{"i":"007","d":"2026-04-03","n":1234.50}', "JSON");
{
  const b = m.typed(typed, [3], 1, 1);
  const head = new DataView(b.buffer, b.byteOffset).getUint32(0, true);
  check([TYPED[head >>> 24], dec.decode(b.subarray(4))], ["number", "-5.00"], "typed");
}
// A worksheet's rows: codes stay text, numbers and dates are values.
{
  const w = m.writeSheet(typed, { names: ["id", "name", "date", "amount", "a<b"], dates: [0, 0, 2, 0, 0], firstStyle: 3 });
  let s = "";
  for (let p; (p = w.next());) s += dec.decode(p);
  check(s.split("</row>")[1], '<row r="2"><c r="A2" t="inlineStr"><is><t>007</t></is></c><c r="B2" t="inlineStr"><is><t>Åsa</t></is></c><c r="C2" s="2"><v>46115</v></c><c r="D2" s="3"><v>1234.50</v></c>', "sheet row");
  check(w.sheet, { longNumbers: 0, earlyDates: 0, offsets: 0, longRow: -1, longCol: -1, formats: ["#,##0.00", "0.00"] }, "sheet notes");
  w.free();
}
// Text by language: the weights say ö is after z.
{
  const r = m.readCsv();
  r.feed(enc.encode("w\nöl\nzoo\nitem 10\nitem 2\nAB\nab\nb\n"), true);
  const w = r.finish();
  const chars = m.run(m.characters(w, 0));
  const order = [..." 0123456789abeilmotzö"];
  const weights = chars.map((c) => [c, [[order.indexOf(c.toLowerCase()) + 1, 0, c === c.toLowerCase() ? 0 : 1]]]);
  check(cells(m.run(m.sort(w, [{ col: 0, weights }]))).flat(), ["ab", "AB", "b", "item 2", "item 10", "zoo", "öl"], "weights");
}

// Two tables: what looks alike is counted, never matched unasked.
const from = (text) => { const r = m.readCsv(); r.feed(enc.encode(text), true); return r.finish(); };
{
  const orders = from("sku,qty\n00123,2\nab ,1\n123,3\n,1\nQ,1\n"), prices = from("code,price\n123,1.10\nAB,2.25\nQ,3\nQ,4\n");
  const said = m.run(m.joinCheck(orders, prices, [[0, 0]], {}, [{ loose: true }, { numbers: true }]));
  check([said.rows, said.matched, said.blank, said.pairs, said.repeats, said.most, said.unmet, said.others.map((o) => o.more)], [5, 2, 1, 3, 1, 2, 1, [1, 1]], "join, counted");
  check(cells(m.run(m.join(orders, prices, [[0, 0]], { loose: true, numbers: true, take: [1] }))).map((r) => r[2]), ["1.10", "2.25", "1.10", null, "3"], "join");
  check(m.run(m.join(orders, prices, [[0, 0]], { all: true, take: [1] })).rows, 6, "a row for each match");
  threw(() => m.run(m.join(orders, prices, [[0, 0]], { all: true, take: [1], most: 5 })), "too-large");
  threw(() => m.run(m.join(orders, prices, [[0, 0]], { take: [2] })), "bad-options");
  check(cells(m.run(m.join(orders, prices, [[0, 0]], { keep: "full", take: [1] }))).at(-1), ["AB", null, "2.25"], "full join");
  check(cells(m.run(m.stack(orders, [{ table: prices, from: [0, null, 1], label: "p" }], { extra: 1, label: "o" }))).slice(4, 6), [["Q", "1", null, "o"], ["123", null, "1.10", "p"]], "stack");
}
{
  let g = from("when,who,price\n2026-01-31,a,0.10\n2026-01-02,a,0.20\n2026-02-01,b,n/a\n2025-12-31,a,1.05\n");
  g = m.run(m.readAs(m.run(m.readAs(g, 2, { kind: "number" })), 0, { kind: "date" }));
  check(cells(m.run(m.group(g, { by: [{ col: 0, part: "month" }], make: [{ fn: "sum", col: 2 }, { fn: "rows" }, { fn: "unread", col: 2 }] }))), [["2026-01", "0.30", "2", "0"], ["2026-02", null, "1", "1"], ["2025-12", "1.05", "1", "0"]], "group");
  check(cells(m.run(m.group(g, { by: [{ col: 1 }], across: { col: 0, part: "year" }, total: true, make: [{ fn: "sum", col: 2 }] }))), [["a", "0.30", "1.05", "1.35"], ["b", null, null, null]], "pivot");
  threw(() => m.run(m.group(g, { by: [], make: [{ fn: "sum", col: 1 }] })), "bad-options");
}
// Options made of noise: refused or done, never a trap.
{
  let seed = 9;
  const next = () => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0) >>> 8;
  let done = 0;
  // Good options first, then a few bytes of them changed.
  const good = [];
  const real = m.job;
  m.job = (kind, _t, w) => { good.push([kind, w.done().slice()]); return null; };
  m.joinCheck(typed, t, [[0, 1], [3, 3]], {}, [{ loose: true }]);
  m.join(typed, t, [[1, 1]], { take: [1, 2], keep: "full", all: true, most: 1000 });
  m.stack(typed, [{ table: t, from: [1, null, 0, 3, 4, 2], label: "x" }], { extra: 1, label: "y" });
  m.group(typed, { by: [{ col: 2, part: "week" }], across: { col: 1 }, total: true, make: [{ fn: "average", col: 3 }, { fn: "different", col: 0 }] });
  delete m.job;
  check(m.job === real, true, "the real job");
  for (let i = 0; i < 40_000; i++) {
    const [kind, from] = good[i % good.length], b = from.slice(0, next() % 9 ? undefined : next() % from.length);
    for (let k = next() % 4; k > 0 && b.length; k--) b[next() % b.length] = next() % 3 ? next() % 6 : next();
    try { m.run(m.job(kind, typed, { done: () => b })).free?.(); done++; } catch (e) { if (m.dead || !e.code) { failures.push(`noise: ${kind} [${b}] ${e}`); break; } }
  }
  if (done < 5000) failures.push(`only ${done} of the noisy jobs ran`);
}

threw(() => m.run(m.filter(t, new Uint8Array([9]))), "bad-program");
threw(() => m.pick(t, [99]), "bad-options");
threw(() => m.readCsv({ separator: "\n" }), "bad-options");
{ const x = m.pick(t, [0]); x.free(); threw(() => m.run(m.trim(x, [0])), "bad-handle"); }

// Nothing is left behind by work that is stopped or freed.
{
  const before = m.memory().used;
  for (let i = 0; i < 200; i++) {
    const j = m.sort(typed, [{ col: 1 }]);
    j.step();
    j.cancel();
    m.run(m.trim(t, [1])).free();
    const k = m.join(typed, t, [[0, 0]], { take: [1] });
    k.step();
    k.cancel();
    m.run(m.group(typed, { by: [{ col: 1 }], make: [{ fn: "sum", col: 3 }] })).free();
    const r = m.readCsv();
    r.feed(enc.encode("a\n1\n"), false);
    r.free();
  }
  const more = m.memory().used - before;
  if (more > 4096) failures.push(`${more} bytes left behind`);
}

// Speed, and a memory limit that ends in an error and not in a hang.
{
  let s = "id,city,price\n";
  for (let i = 0; i < 300_000; i++) s += `${i},${["Oslo", "Paris", "Wien"][i % 3]},${((i * 7919) % 100_000) / 100}\n`;
  const b = enc.encode(s);
  let t0 = performance.now();
  const r = m.readCsv();
  r.feed(b, true);
  const big = r.finish();
  const read = performance.now() - t0;
  t0 = performance.now();
  const n = m.run(m.readAs(big, 2, { kind: "number" }));
  const sorted = m.run(m.sort(n, [{ col: 2 }]));
  const sort = performance.now() - t0;
  check(sorted.rows, 300_000, "rows");
  console.log(`300,000 rows (${(b.length / 1e6).toFixed(1)} MB): read ${read.toFixed(0)} ms, numbers and sort ${sort.toFixed(0)} ms, ${(m.memory().used / 1e6).toFixed(0)} MB`);
  if (read > 5000 || sort > 5000) failures.push("too slow");
  const small = await load(bytes);
  small.limit(3 << 20);
  { const r = small.readCsv(); threw(() => r.feed(b, true), "no-memory"); r.free(); }
if (small.dead) failures.push("running out of memory stopped the module");
  small.limit(0xffffffff);
  { const r = small.readCsv(); r.feed(enc.encode("a\n1\n"), true); check(r.finish().rows, 1, "after no-memory"); }
}

if (failures.length) {
  console.error(`smoke test failed (${failures.length}):\n  ${failures.slice(0, 30).join("\n  ")}`);
  process.exit(1);
}
console.log("smoke test passed");
