# Contributing

## Ground rules

- **From scratch.** A module is our own implementation. Study the best
  open-source projects in the area (and credit them in the module's README),
  then write it anew and make it a little better: faster, smaller, more
  robust. Do not copy, vendor or wrap another library's code. The one
  exception is something impossible to match (FFmpeg-sized), and that is a
  decision for the owner, recorded in `docs/ROADMAP.md`.
- **No runtime dependencies.** A module's core crate has none; its
  WebAssembly crate depends only on the core. Test-time tools (zxing-cpp in
  `bench/compare.py`) are fine, never shipped.
- **Measured, not assumed.** A change that claims speed, size or decode
  rate shows the numbers (`rates`, `qr_rates`, `speed`, `bench.mjs`,
  `scripts/check-wasm.sh`) before and after, in the PR and in
  `docs/STATE.md`.
- **Docs move with code.** `CHANGELOG.md` under Unreleased for every
  change a user can see; `docs/STATE.md` when what is being built changes;
  the module README when its API, numbers or credits change.

## Layout

- `crates/<module>/`: the pure Rust core, `no_std` with `alloc` where
  practical, tested natively (`cargo test -p limetools-<module>`).
- `wasm/<module>/`: the export layer (`src/lib.rs`), the dependency-free
  JavaScript loader (`<module>.js`), a smoke test (`smoke.mjs`) run under
  node, a demo page, and `size-budget` (bytes; CI fails above it).

A new module: copy the shape of `barcode`, add its tag to the release
process (nothing to change: tags are `<module>-v<version>`), add a
`size-budget`, and list it in the root README.

## Checks (what CI runs)

```
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-targets
cargo run --release -p limetools-barcode --features testkit --example rates -- --n 20 --min 95 --max-wrong 5
cargo run --release -p limetools-barcode --features testkit --example qr_rates -- --n 20 --min 88 --max-wrong 0
./scripts/check-versions.sh
./scripts/check-wasm.sh        # needs node and the wasm32-unknown-unknown target
```

## Licensing of contributions

By contributing you license your contribution under the Apache License,
Version 2.0, and agree that it is distributed as part of limetools under
the GNU AGPL version 3 or later. You keep your copyright.
