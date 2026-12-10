# Releasing a module

Each module is versioned and released on its own, from a tag
`<module>-v<version>` (`barcode-v0.1.0`). A page loads only the module it
uses, at the version it pins.

1. On `main`, with CI green: set the version in `crates/<module>/Cargo.toml`
   and `wasm/<module>/Cargo.toml` (they must match;
   `scripts/check-versions.sh` says so), run `cargo build` to update
   `Cargo.lock`.
2. In `CHANGELOG.md`, move the module's Unreleased entries under
   `## [<module> <version>] - <date>`. The release notes are that section
   (`scripts/changelog-section.sh <module> <version>`).
3. Check locally: `./scripts/package.sh <module> <version>` builds, runs
   the smoke test, holds the module to its size budget, and writes
   `dist/<module>-<version>-wasm.zip` and `dist/SHA256SUMS`.
4. Commit, push, wait for CI, then tag and push the tag:
   `git tag <module>-v<version> && git push origin <module>-v<version>`.
5. `.github/workflows/release.yml` runs the module's tests and
   `scripts/package.sh` again on a clean runner and publishes a GitHub
   Release named `<module> <version>` with the zip and `SHA256SUMS`.

The zip holds `<module>.wasm`, `<module>.js`, the module's README (its
API), a demo `index.html`, `LICENSE`, `LICENSING.md`, `NOTICE`, and a
`SHA256SUMS` of those files. To consume a release:

```
curl -LO https://github.com/Chimi6/limetools/releases/download/barcode-v0.1.0/barcode-0.1.0-wasm.zip
curl -LO https://github.com/Chimi6/limetools/releases/download/barcode-v0.1.0/SHA256SUMS
sha256sum -c SHA256SUMS
unzip barcode-0.1.0-wasm.zip && (cd barcode-0.1.0-wasm && sha256sum -c SHA256SUMS)
```

then serve `barcode.wasm` and `barcode.js` with the page.
