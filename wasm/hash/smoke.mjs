// Proves the module in the browser's execution model under node: loads it,
// checks every algorithm against node:crypto (and zlib's CRC-32) over random
// data at every length up to past two SHA-512 blocks and in random pieces,
// NIST-style Monte Carlo chains, several algorithms in one pass, the
// zero-copy input path, inputs larger than one slice, the API's errors,
// and a speed floor.
// Run from the repository root after building for wasm32.
import { readFileSync } from "node:fs";
import { createHash, randomBytes } from "node:crypto";
import { crc32 } from "node:zlib";
import { ALGORITHMS, DIGEST_LENGTHS, SLICE, hex, load } from "./hash.js";

const wasmPath = process.argv[2] ?? new URL("../../target/wasm32-unknown-unknown/release/limetools_hash_wasm.wasm", import.meta.url);
const hash = await load(readFileSync(wasmPath));
const failures = [];
const check = (condition, what) => { if (!condition) failures.push(what); };

const cargoVersion = readFileSync(new URL("./Cargo.toml", import.meta.url), "utf8").match(/^version = "(.*)"/m)[1];
check(hash.version === cargoVersion, `version ${hash.version} vs Cargo.toml ${cargoVersion}`);
check(ALGORITHMS.join() === "md5,sha1,sha224,sha256,sha384,sha512,crc32", "algorithm order");

/** node's answer, as hex. */
function want(algo, data) {
  if (algo === "crc32") return (crc32(data) >>> 0).toString(16).padStart(8, "0");
  return createHash(algo).update(data).digest("hex");
}

// Known answers through the JS API, names in either spelling.
check(hex(hash.digest("sha256", "abc")) === "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "sha256(abc)");
check(hex(hash.digest("SHA-1", new TextEncoder().encode("abc"))) === "a9993e364706816aba3e25717850c26c9cd0d89d", "SHA-1 name");
check(hex(hash.digest("MD5", "")) === "d41d8cd98f00b204e9800998ecf8427e", "md5 empty");
check(hex(hash.digest("crc32", "123456789")) === "cbf43926", "crc32 check value");
check(hex(hash.digest("sha512", "é")) === want("sha512", Buffer.from("é")), "strings are UTF-8");

// Every length 0..=600, each algorithm, one-shot and in random pieces.
let seed = 12345;
const rand = (n) => { seed = (Math.imul(seed, 1103515245) + 12345) >>> 0; return seed % n; };
const data = new Uint8Array(randomBytes(4096));
let lengths = 0;
for (let len = 0; len <= 600; len++) {
  const m = data.subarray(0, len);
  for (const algo of ALGORITHMS) {
    const w = want(algo, m);
    const one = hex(hash.digest(algo, m));
    check(one === w, `${algo} one-shot len ${len}: ${one} != ${w}`);
    const h = hash.create(algo);
    for (let i = 0; i < len;) { const n = Math.min(rand(140), len - i); h.update(m.subarray(i, i + n)); i += n; }
    const pieces = hex(h.digest());
    check(pieces === w, `${algo} pieces len ${len}`);
  }
  // All seven in one pass, in random pieces.
  const all = hash.create(ALGORITHMS);
  for (let i = 0; i < len;) { const n = Math.min(rand(300), len - i); all.update(m.subarray(i, i + n)); i += n; }
  const got = all.digest();
  for (const algo of ALGORITHMS) check(hex(got[algo]) === want(algo, m), `${algo} in one pass len ${len}`);
  lengths++;
}

// Random lengths of random data, up to a few hundred KB, through digestAll.
for (let k = 0; k < 40; k++) {
  const m = new Uint8Array(randomBytes(rand(300_000)));
  const got = hash.digestAll(m, ALGORITHMS);
  for (const algo of ALGORITHMS) check(hex(got[algo]) === want(algo, m), `${algo} digestAll random ${m.length}`);
  check(got.md5.length === DIGEST_LENGTHS.md5 && got.sha384.length === 48, "digest lengths");
}

// NIST Monte Carlo shape (SHAVS 6.4): MD[i] = H(MD[i-3] || MD[i-2] || MD[i-1]),
// 1000 steps a checkpoint, 20 checkpoints, against node.
for (const algo of ["md5", "sha1", "sha224", "sha256", "sha384", "sha512"]) {
  let ours = new Uint8Array(randomBytes(DIGEST_LENGTHS[algo]));
  let theirs = Buffer.from(ours);
  for (let j = 0; j < 20; j++) {
    let a = ours, b = ours, c = ours;
    let x = theirs, y = theirs, z = theirs;
    for (let i = 0; i < 1000; i++) {
      const m = new Uint8Array(a.length * 3);
      m.set(a, 0); m.set(b, a.length); m.set(c, 2 * a.length);
      [a, b, c] = [b, c, hash.digest(algo, m)];
      [x, y, z] = [y, z, createHash(algo).update(Buffer.concat([x, y, z])).digest()];
    }
    ours = c; theirs = z;
  }
  check(hex(ours) === theirs.toString("hex"), `${algo} Monte Carlo`);
}

// Inputs bigger than a slice, fed whole and through digestAll.
{
  const big = new Uint8Array(SLICE * 2 + 12345);
  for (let i = 0; i < big.length; i++) big[i] = (i * 7919) >>> 3;
  const h = hash.create(["sha256", "md5"]);
  h.update(big);
  const got = h.digest();
  check(hex(got.sha256) === want("sha256", big) && hex(got.md5) === want("md5", big), "update over several slices");
  check(hex(hash.digest("sha1", big)) === want("sha1", big), "one-shot over several slices");
}

// Zero-copy: write straight into the module's buffer, commit part of it.
{
  const h = hash.create("sha384");
  const m = new Uint8Array(randomBytes(100_000));
  for (let i = 0; i < m.length; i += 30_000) {
    const piece = m.subarray(i, i + 30_000);
    const view = h.input(40_000);
    view.set(piece);
    h.commit(piece.length);
  }
  check(hex(h.digest()) === want("sha384", m), "input/commit");
}

// Many hashers alive at once, interleaved; handles are reused.
{
  const m = new Uint8Array(randomBytes(5000));
  const hs = ALGORITHMS.flatMap((a) => [hash.create(a), hash.create(a)]);
  for (let i = 0; i < m.length; i += 777) for (const h of hs) h.update(m.subarray(i, i + 777));
  hs.forEach((h, k) => check(hex(h.digest()) === want(ALGORITHMS[k >> 1], m), `interleaved ${k}`));
  const dropped = hash.create("md5");
  dropped.update(m);
  dropped.free();
  check(hex(hash.create("md5").update(m).digest()) === want("md5", m), "handle reuse after free");
}

// Errors.
const throws = (f, what) => { let threw = false; try { f(); } catch { threw = true; } check(threw, what); };
throws(() => hash.create("sha3-256"), "unknown algorithm throws");
throws(() => hash.create([]), "no algorithm throws");
throws(() => hash.digest("md5", 42), "non-bytes throws");
{
  const h = hash.create("md5");
  h.digest();
  throws(() => h.update(new Uint8Array(1)), "update after digest throws");
  throws(() => h.digest(), "digest twice throws");
  const g = hash.create("md5");
  g.input(10);
  throws(() => g.commit(1 << 30), "commit past the buffer throws");
  g.free();
}

// Speed floor (generous for CI machines; bench.mjs has the real numbers).
{
  const m = new Uint8Array(32 << 20);
  const t = performance.now();
  hash.create(["md5", "sha256"]).update(m).digest();
  const mbps = 32 / ((performance.now() - t) / 1000);
  console.log(`md5+sha256 over 32 MB: ${mbps.toFixed(0)} MB/s`);
  check(mbps > 60, `md5+sha256 at ${mbps.toFixed(0)} MB/s`);
}

if (failures.length) {
  console.error(`smoke test failed (${failures.length}):\n  ${failures.slice(0, 30).join("\n  ")}`);
  process.exit(1);
}
console.log(`smoke test passed (${ALGORITHMS.length} algorithms, ${lengths} lengths, Monte Carlo, against node:crypto)`);
