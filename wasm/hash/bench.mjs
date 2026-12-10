// Throughput of the module under node, against Web Crypto's one-shot
// digest (crypto.subtle) and node:crypto (OpenSSL, native: an upper bound
// no browser code reaches), and optionally against another streaming
// implementation exporting `createHasher(algo)` with update()/digest()
// (LimeKit's TypeScript hashers, bundled to ES):
//
//   node wasm/hash/bench.mjs [hash.wasm] [--mb 64] [--other path.mjs]
//
// Streams are fed in 1 MiB updates, like a file read in a Worker. Best of
// five runs; MB is 2^20 bytes.
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { pathToFileURL } from "node:url";
import { load } from "./hash.js";

const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(name);
  if (i < 0) return fallback;
  const [v] = args.splice(i, 2).slice(1);
  return v;
};
const mb = Number(opt("--mb", 64));
const otherPath = opt("--other", null);
const wasmPath = args[0] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_hash_wasm.wasm", import.meta.url);
const hash = await load(readFileSync(wasmPath));
const other = otherPath ? await import(pathToFileURL(otherPath).href) : null;

const data = new Uint8Array(mb << 20);
for (let i = 0; i < data.length; i++) data[i] = Math.imul(i, 2654435761) >>> 24;
const CHUNK = 1 << 20;
const RUNS = 5;

async function best(f) {
  await f(); // warm
  let t = Infinity;
  for (let r = 0; r < RUNS; r++) {
    const t0 = performance.now();
    await f();
    t = Math.min(t, performance.now() - t0);
  }
  return Math.round(mb / (t / 1000));
}

const NODE = { md5: "md5", sha1: "sha1", sha224: "sha224", sha256: "sha256", sha384: "sha384", sha512: "sha512" };
const SUBTLE = { sha1: "SHA-1", sha256: "SHA-256", sha384: "SHA-384", sha512: "SHA-512" };
const OTHER = { md5: "MD5", sha1: "SHA-1", sha256: "SHA-256", sha384: "SHA-384", sha512: "SHA-512" };

const rows = [];
for (const algo of ["md5", "sha1", "sha224", "sha256", "sha384", "sha512", "crc32"]) {
  const want = NODE[algo] ? createHash(NODE[algo]).update(data).digest("hex") : null;
  let got;
  const module = await best(() => {
    const h = hash.create(algo);
    for (let o = 0; o < data.length; o += CHUNK) h.update(data.subarray(o, o + CHUNK));
    got = hash.hex(h.digest());
  });
  if (want && got !== want) throw new Error(`${algo}: module ${got} != node ${want}`);
  const row = { algo, module };
  if (other && OTHER[algo]) {
    row.other = await best(() => {
      const h = other.createHasher(OTHER[algo]);
      for (let o = 0; o < data.length; o += CHUNK) h.update(data.subarray(o, o + CHUNK));
      h.digest();
    });
  }
  if (SUBTLE[algo]) row.webcrypto = await best(() => crypto.subtle.digest(SUBTLE[algo], data));
  if (NODE[algo]) row.node = await best(() => createHash(NODE[algo]).update(data).digest());
  rows.push(row);
}
{
  const five = ["md5", "sha1", "sha256", "sha384", "sha512"];
  const module = await best(() => {
    const h = hash.create(five);
    for (let o = 0; o < data.length; o += CHUNK) h.update(data.subarray(o, o + CHUNK));
    h.digest();
  });
  const row = { algo: "md5+sha1+sha256+sha384+sha512", module };
  if (other) {
    row.other = await best(() => {
      const hs = five.map((a) => other.createHasher(OTHER[a]));
      for (let o = 0; o < data.length; o += CHUNK) for (const h of hs) h.update(data.subarray(o, o + CHUNK));
      for (const h of hs) h.digest();
    });
  }
  rows.push(row);
}
console.log(`node ${process.version}, ${mb} MB, MB/s, best of ${RUNS}`);
console.log(`| algorithm | module |${other ? " other (--other) |" : ""} Web Crypto (one-shot) | node:crypto (native) |`);
console.log(`|---|--:|${other ? "--:|" : ""}--:|--:|`);
for (const r of rows) {
  console.log(`| ${r.algo} | ${r.module} |${other ? ` ${r.other ?? ""} |` : ""} ${r.webcrypto ?? ""} | ${r.node ?? ""} |`);
}
