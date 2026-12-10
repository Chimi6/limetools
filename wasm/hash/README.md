# hash in the browser

`hash.wasm` computes MD5, SHA-1, SHA-224, SHA-256, SHA-384, SHA-512 and
CRC-32 inside the visitor's browser, streaming, several algorithms over
one pass of the data, so a file of any size can be checked against the
checksum its download page publishes without being read into memory or
leaving the machine. It is 25 KB (9.4 KB brotli, 11 KB gzipped), has no
dependencies and no JavaScript beyond `hash.js`, and needs no SIMD (it
runs wherever WebAssembly does).

## Use it on a page

Put `hash.wasm` and `hash.js` next to your page and:

```html
<script type="module">
  import { load, hex } from "./hash.js";
  const hash = await load(new URL("./hash.wasm", import.meta.url));

  hex(hash.digest("sha256", "abc")); // "ba7816bf..."

  // A file, streamed, three algorithms in one pass:
  const h = hash.create(["md5", "sha1", "sha256"]);
  const reader = file.stream().getReader();
  for (let r; !(r = await reader.read()).done; ) h.update(r.value);
  const { md5, sha1, sha256 } = h.digest(); // Uint8Arrays
</script>
```

Do it in a Web Worker for big files, so the page stays responsive.
`index.html` in this folder is a complete page (drop a file, see its
digests, paste a checksum to verify). It must be served over HTTP(S):
browsers refuse to fetch a module from `file://`.

When the whole input is already in memory and only one SHA digest is
wanted, the browser's own `crypto.subtle.digest` is as fast or faster
(it uses the processor's SHA instructions): see "Speed" in
`crates/hash/README.md`. This module is for MD5 and CRC-32 (Web Crypto has
neither), for streams, and for several algorithms in one pass.

## API (`hash.js`)

Names are `md5`, `sha1`, `sha224`, `sha256`, `sha384`, `sha512`, `crc32`
(`ALGORITHMS`); `"SHA-256"`-style names work too. Data is a `Uint8Array`
(or any typed array or `ArrayBuffer`), or a string, hashed as UTF-8.

- **`load(source)`** (or `HashModule.load`): `source` is a URL, a
  `Response`, an `ArrayBuffer` or a `Uint8Array` of `hash.wasm`.
- **`hash.digest(algorithm, data)`**: one-shot; a `Uint8Array`.
- **`hash.digestAll(data, algorithms)`**: one-shot, several in one pass;
  `{ name: Uint8Array }`.
- **`hash.create(algorithm | algorithms)`**: a streaming hasher.
  - **`h.update(data)`**: copies `data` into the module, at most 4 MiB
    (`SLICE`) at a time, and hashes it. Returns `h`.
  - **`h.input(n)`** and **`h.commit(k)`**: the zero-copy path. `input`
    returns a view of the module's own input buffer (`n` bytes, valid until
    the next call into the module); write into it, then `commit(k)` hashes
    its first `k` bytes.
  - **`h.digest()`**: finishes; a `Uint8Array` for a hasher made with one
    name, `{ name: Uint8Array }` for a list. The hasher is done after it.
  - **`h.free()`**: drops an unfinished hasher.
- **`hex(bytes)`** (also `hash.hex`): lower-case hexadecimal. CRC-32 comes
  out big-endian, as `crc32` tools print it.
- **`hash.version`**, **`ALGORITHMS`**, **`DIGEST_LENGTHS`**, **`SLICE`**.

Errors throw: an unknown algorithm, data that is not bytes or a string, a
hasher used after `digest`. A call that traps (the module ran out of
memory) throws too; the module makes a fresh instance first, so later
calls work, and hashers made before it throw when used.

## Size and speed

`hash.wasm` 0.1.0: 25,130 bytes, 11,211 gzipped, 9,440 brotli
(`size-budget` 27,000 in CI). The crate is `no_std` with a trapping panic
handler and a ~400-byte size-class allocator (`src/heap.rs`): Rust's
standard panic machinery and dlmalloc were 13 KB of the first 38.5 KB
build. Built with the workspace's `opt-level = "s"`; `3` measured within
2% for 19% more bytes. Throughput (node and Firefox, against LimeKit's
former TypeScript hashers and Web Crypto) is in `crates/hash/README.md`:
in Firefox, MD5 842 MB/s, SHA-1 727, SHA-256 358, SHA-512 516, CRC-32 2560,
five to nine times the TypeScript.

## Build it

```
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown -p limetools-hash-wasm
node wasm/hash/smoke.mjs
node wasm/hash/bench.mjs [--other some-ts-hashers.mjs]
```

`scripts/check-wasm.sh hash` builds it the way releases do, runs the smoke
test and checks the size budget.

## How it works

`src/exports.rs` has nine C-ABI exports over the module's linear memory:
`input(len)` (the input buffer, grown as needed and kept), `create(bits)`,
`update(handle, len)`, `finish(handle)`, `discard(handle)`,
`digest(bits, len)`, `output_ptr()` and `version_ptr`/`version_len`.
Algorithms are a bit set, so one handle runs several. The hashing is
`crates/hash`; its README explains the method, the tests and the credits.
