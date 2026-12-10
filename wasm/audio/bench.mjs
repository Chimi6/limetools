// node wasm/audio/bench.mjs [audio.wasm] [scalar audio.wasm]
// The module (and optionally a build without SIMD, for comparison) against
// the JavaScript WSOLA spike, on three minutes of stereo at 44.1 kHz.
// A scalar build: CARGO_ENCODED_RUSTFLAGS= cargo build --release
//   --target wasm32-unknown-unknown -p limetools-audio-wasm, then copy it.
import { readFileSync } from "node:fs";
import { AudioEngine } from "./audio.js";
import { runBench } from "./bench.js";

const [simd = "target/wasm32-unknown-unknown/release/limetools_audio_wasm.wasm", scalar] = process.argv.slice(2);
const engines = { simd: await AudioEngine.load(readFileSync(simd)) };
if (scalar) engines.scalar = await AudioEngine.load(readFileSync(scalar));
const rows = runBench(engines, { log: console.log });
console.log("\n| benchmark (node " + process.version + ") | ms |\n|---|--:|");
for (const [label, ms] of rows) console.log(`| ${label} | ${ms} |`);
