// Times the module on a big CSV: node wasm/table/bench.mjs file.csv [table.wasm]
// The columns are found by name in the shop-orders file LimeKit's bench
// makes; any other file is only read, guessed and written.
import { closeSync, openSync, readFileSync, readSync, statSync } from "node:fs";
import { PIECE, Program, load } from "./table.js";

const [file, wasm = new URL("../../target/wasm32-unknown-unknown/release/limetools_table_wasm.wasm", import.meta.url)] = process.argv.slice(2);
const m = await load(readFileSync(wasm));
const size = statSync(file).size;
let longest = 0;
const time = (what, f) => {
  const t0 = performance.now();
  longest = 0;
  const r = f();
  console.log(`${(performance.now() - t0).toFixed(0).padStart(7)} ms  ${what}${longest ? ` (longest step ${longest.toFixed(0)} ms)` : ""}`);
  return r;
};
const run = (j) => { for (;;) { const t = performance.now(); const done = j.step(); longest = Math.max(longest, performance.now() - t); if (done) break; } const t = performance.now(); const r = j.result(); longest = Math.max(longest, performance.now() - t); return r; };
const fd = openSync(file);
const reader = m.readCsv();
const t = time(`read ${(size / 1e6).toFixed(0)} MB`, () => {
  for (let at = 0; at < size;) {
    const b = reader.input(Math.min(PIECE, size - at));
    const n = readSync(fd, b, 0, b.length, at);
    at += n;
    const s = performance.now();
    reader.commit(n, at >= size);
    longest = Math.max(longest, performance.now() - s);
  }
  return reader.partial();
});
closeSync(fd);
const names = reader.names;
reader.free();
console.log(`${t.rows} rows, ${t.cols} columns, ${(m.memory().used / 1e6).toFixed(0)} MB in use, ${(m.memory().total / 1e6).toFixed(0)} MB taken`);
const guesses = time("guess every column", () => names.map((_, c) => run(m.guess(t, c, { blanks: ["N/A", "-"] }))));
let typed = time("read every typed column", () => guesses.reduce((t, g, c) => (g.kind === "text" ? t : run(m.readAs(t, c, g))), t));
console.log(guesses.map((g, i) => `${names[i]} ${g.kind}`).join(", "));
const col = (n) => names.indexOf(n);
if (col("total") >= 0) {
  const total = col("total"), email = col("email"), city = col("city"), customer = col("customer");
  const s = time("sort by number", () => run(m.sort(typed, [{ col: total }])));
  time("sort by date", () => run(m.sort(typed, [{ col: col("date") }]))).free();
  const weights = (c) => run(m.characters(typed, c)).map((x) => [x, [[x.normalize("NFD").toLowerCase().codePointAt(0) % 250 + 1, x.length, x === x.toLowerCase() ? 0 : 1]]]);
  time("sort by text, few values", () => run(m.sort(typed, [{ col: customer, weights: weights(customer) }]))).free();
  time("sort by text, all different", () => run(m.sort(typed, [{ col: email, weights: weights(email) }]))).free();
  time("filter: contains", () => run(m.filter(typed, new Program().text(email, "contains", "müller")))).free();
  time("filter: between", () => run(m.filter(typed, new Program().between(total, "100", "200")))).free();
  time("different cities, counted", () => run(m.distinct(typed, city, { limit: 1000 }))).free();
  time("different emails, counted", () => run(m.distinct(typed, email, { limit: 1000 }))).free();
  time("replace in a column", () => run(m.replace(typed, [city], "Oslo", "Bergen"))).free();
  time("trim a column", () => run(m.trim(typed, [email]))).free();
  time("remove copies by email", () => run(m.dedupe(typed, [email]))).free();
  time("split emails", () => run(m.split(typed, email, { by: "@", max: 2 }))).free();
  time("join two columns", () => run(m.merge(typed, [customer, city], { separator: ", " }))).free();
  time("fill blanks from above", () => run(m.fill(typed, [col("note")], null))).free();
  // A hundred thousand customers looked up by email, and a small list by city.
  const people = m.slice(run(m.dedupe(typed, [email])), 0, 100_000);
  console.log(time("join, counted: 100,000 by email", () => run(m.joinCheck(typed, people, [[email, email]], {}, [{ loose: true }, { numbers: true }]))));
  time("join: 100,000 by email, 3 columns", () => run(m.join(typed, people, [[email, email]], { take: [customer, city, total] }))).free();
  time("join by number", () => run(m.join(typed, people, [[total, total]], { take: [city] }))).free();
  time("stack: the same rows again", () => run(m.stack(typed, [{ table: typed, from: names.map((_, i) => i), label: "b" }], { label: "a" }))).free();
  time("group by city: rows, sum, average", () => run(m.group(typed, { by: [{ col: city }], make: [{ fn: "rows" }, { fn: "sum", col: total }, { fn: "average", col: total }] }))).free();
  time("group by email: sum", () => run(m.group(typed, { by: [{ col: email }], make: [{ fn: "sum", col: total }] }))).free();
  time("months across, cities down", () => run(m.group(typed, { by: [{ col: city }], across: { col: col("date"), part: "month" }, total: true, make: [{ fn: "sum", col: total }] }))).free();
  console.log(time("sum", () => run(m.stats(typed, total))));
  time("2,000 windows of 60 rows, sorted", () => { for (let i = 0; i < 2000; i++) m.window(s, names.map((_, c) => c), (i * 499) % s.rows, 60); });
  time("write CSV, sorted", () => { const w = m.writeCsv(s, { header: names, crlf: true }); let n = 0; for (let p; (p = w.next());) n += p.length; w.free(); return n; });
}
console.log(`${(m.memory().used / 1e6).toFixed(0)} MB in use, ${(m.memory().total / 1e6).toFixed(0)} MB taken`);
