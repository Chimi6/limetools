// Browser benchmark of the matte module against onnxruntime-web (test time
// only): headless Firefox (WebDriver BiDi) and Chrome (DevTools protocol),
// one page load per engine and thread count, cross-origin isolated.
//
//   node bench/matte/browser.mjs --ort ORT_DIST --onnx isnet_fp16.onnx \
//     --matte isnet.matte --image IMAGE.rgba [--threads 1,4,8] [--runs 3] \
//     [--browsers firefox,chrome] [--engines matte,ort] [--port 9667]
//
// Firefox is started as `firefox` or, if that is missing, the flatpak
// org.mozilla.firefox; Chrome as `google-chrome` (or $CHROME). Builds of
// the module must exist in target/matte (scripts/check-wasm.sh matte).
// Prints one JSON line per measurement and a Markdown table.

import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";

const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 ? args[i + 1] : fallback;
};
const root = path.resolve(new URL("../../", import.meta.url).pathname);
const ortDist = path.resolve(opt("ort"));
const onnx = path.resolve(opt("onnx"));
const matteModel = path.resolve(opt("matte"));
const image = path.resolve(opt("image"));
const threadsList = opt("threads", "1,4,8").split(",").map(Number);
const runs = Number(opt("runs", "3"));
const browsers = opt("browsers", "firefox,chrome").split(",");
const engines = opt("engines", "matte,ort").split(",");
const port = Number(opt("port", "9667"));

// The served folder.
const web = path.join(root, "bench/out/matte-web");
fs.rmSync(web, { recursive: true, force: true });
fs.mkdirSync(path.join(web, "matte"), { recursive: true });
fs.mkdirSync(path.join(web, "ort"), { recursive: true });
const link = (from, to) => fs.symlinkSync(from, path.join(web, to));
link(path.join(root, "bench/matte/bench.html"), "index.html");
link(path.join(root, "wasm/matte/matte.js"), "matte/matte.js");
link(path.join(root, "wasm/matte/matte-worker.js"), "matte/matte-worker.js");
link(path.join(root, "target/matte/wasm32-wasip1-threads/release/limetools_matte_wasm.wasm"), "matte/matte-threads.wasm");
link(path.join(root, "target/matte/wasm32-unknown-unknown/release/limetools_matte_wasm.wasm"), "matte/matte.wasm");
for (const f of ["ort.wasm.min.mjs", "ort-wasm-simd-threaded.wasm", "ort-wasm-simd-threaded.mjs"]) link(path.join(ortDist, f), `ort/${f}`);
link(onnx, "isnet.onnx");
link(matteModel, "isnet.matte");
link(image, path.basename(image).replace(/^.*-(\d+x\d+)\.rgba$/, "img-$1.rgba"));
const imageName = path.basename(image).replace(/^.*-(\d+x\d+)\.rgba$/, "img-$1.rgba");

const MIME = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm" };
const server = http.createServer((req, res) => {
  const p = decodeURIComponent(new URL(req.url, "http://x").pathname);
  const file = path.join(web, p === "/" ? "index.html" : p);
  if (!file.startsWith(web) || !fs.existsSync(file)) {
    res.writeHead(404);
    return res.end();
  }
  const body = fs.readFileSync(file);
  res.writeHead(200, {
    "Content-Type": MIME[path.extname(file)] ?? "application/octet-stream",
    "Content-Length": body.length,
    "Cross-Origin-Opener-Policy": "same-origin",
    "Cross-Origin-Embedder-Policy": "require-corp",
    "Cache-Control": "no-store",
  });
  res.end(body);
});
await new Promise((r) => server.listen(port, "127.0.0.1", r));
const base = `http://127.0.0.1:${port}/`;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function connect(url) {
  for (let i = 0; i < 120; i++) {
    try {
      return await new Promise((res, rej) => {
        const w = new WebSocket(typeof url === "function" ? url() : url);
        w.onopen = () => res(w);
        w.onerror = rej;
      });
    } catch {
      await sleep(500);
    }
  }
  throw new Error(`could not connect to ${url}`);
}
function rpc(ws, onEvent = () => {}) {
  let id = 0;
  const pending = new Map();
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    if (msg.id != null && pending.has(msg.id)) {
      const p = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error || msg.type === "error") p.rej(new Error(JSON.stringify(msg.error ?? msg.message)));
      else p.res(msg.result);
    } else onEvent(msg);
  };
  return (method, params = {}, extra = {}) =>
    new Promise((res, rej) => {
      const i = ++id;
      pending.set(i, { res, rej });
      ws.send(JSON.stringify({ id: i, method, params, ...extra }));
    });
}

async function firefox() {
  const prof = fs.existsSync(`${os.homedir()}/.var/app/org.mozilla.firefox`)
    ? `${os.homedir()}/.var/app/org.mozilla.firefox/cache/claude-matte/profile`
    : path.join(os.tmpdir(), "claude-matte-profile");
  fs.rmSync(prof, { recursive: true, force: true });
  fs.mkdirSync(prof, { recursive: true });
  fs.writeFileSync(`${prof}/user.js`, 'user_pref("browser.shell.checkDefaultBrowser", false);\nuser_pref("datareporting.policy.dataSubmissionEnabled", false);\n');
  const bidiPort = port + 1;
  let cmd = ["firefox"];
  try {
    execFileSync("which", ["firefox"], { stdio: "ignore" });
  } catch {
    cmd = ["flatpak", "run", "org.mozilla.firefox"];
  }
  const proc = spawn(cmd[0], [...cmd.slice(1), "--headless", "--profile", prof, "--remote-debugging-port", String(bidiPort), "--no-remote", "about:blank"], { stdio: "ignore" });
  const ws = await connect(`ws://127.0.0.1:${bidiPort}/session`);
  const send = rpc(ws);
  await send("session.new", { capabilities: {} });
  const tree = await send("browsingContext.getTree", {});
  const context = tree.contexts[0].context;
  return {
    name: "firefox",
    async measure(url) {
      await send("browsingContext.navigate", { context, url, wait: "complete" });
      const r = await send("script.evaluate", { expression: "window.bench()", target: { context }, awaitPromise: true, serializationOptions: { maxObjectDepth: 4 } });
      if (r.type === "exception") throw new Error(JSON.stringify(r.exceptionDetails?.text));
      const v = r.result.value.find(([k]) => k === "times");
      void v;
      return Object.fromEntries(r.result.value.map(([k, x]) => [k, x.type === "array" ? x.value.map((e) => e.value) : x.value]));
    },
    async close() {
      try {
        await send("browser.close", {});
      } catch {}
      proc.kill();
    },
  };
}

async function chrome() {
  const dir = path.join(os.tmpdir(), "claude-matte-chrome");
  fs.rmSync(dir, { recursive: true, force: true });
  const cdpPort = port + 2;
  const bin = process.env.CHROME ?? "google-chrome";
  const proc = spawn(bin, ["--headless=new", `--remote-debugging-port=${cdpPort}`, `--user-data-dir=${dir}`, "--no-first-run", "--no-default-browser-check", "--enable-precise-memory-info", "about:blank"], { stdio: "ignore" });
  let version;
  for (let i = 0; i < 60 && !version; i++) {
    try {
      version = await (await fetch(`http://127.0.0.1:${cdpPort}/json/version`)).json();
    } catch {
      await sleep(500);
    }
  }
  const ws = await connect(version.webSocketDebuggerUrl);
  const send = rpc(ws);
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  const s = (method, params) => send(method, params, { sessionId });
  await s("Page.enable", {});
  return {
    name: "chrome",
    async measure(url) {
      await s("Page.navigate", { url });
      for (let i = 0; i < 100; i++) {
        const r = await s("Runtime.evaluate", { expression: "typeof window.bench", returnByValue: true });
        if (r.result.value === "function") break;
        await sleep(100);
      }
      const r = await s("Runtime.evaluate", { expression: "window.bench()", awaitPromise: true, returnByValue: true });
      if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
      return r.result.value;
    },
    async close() {
      try {
        await send("Browser.close", {});
      } catch {}
      proc.kill();
    },
  };
}

const results = [];
for (const b of browsers) {
  const browser = b === "firefox" ? await firefox() : await chrome();
  try {
    for (const threads of threadsList) {
      for (const engine of engines) {
        const url = `${base}?engine=${engine}&threads=${threads}&runs=${runs}&image=${imageName}`;
        const r = await browser.measure(url);
        r.browser = browser.name;
        results.push(r);
        console.log(JSON.stringify(r));
      }
    }
  } finally {
    await browser.close();
  }
}
server.close();

const mb = (v) => (v ? `${(v / 1e6).toFixed(0)} MB` : "–");
console.log("\n| browser | threads | onnxruntime-web 1.21 | matte | ratio | matte wasm memory | page memory (ort / matte) |");
console.log("|---|--:|--:|--:|--:|--:|--:|");
for (const b of browsers) {
  for (const t of threadsList) {
    const o = results.find((r) => r.browser === b && r.threads === t && r.engine === "ort");
    const m = results.find((r) => r.browser === b && r.threads === t && r.engine === "matte");
    const ratio = o && m ? `${(o.median / m.median).toFixed(2)}x` : "–";
    console.log(`| ${b} | ${t} | ${o ? o.median.toFixed(0) + " ms" : "–"} | ${m ? m.median.toFixed(0) + " ms" : "–"} | ${ratio} | ${mb(m?.wasmMemory)} | ${mb(o?.uaMemory)} / ${mb(m?.uaMemory)} |`);
  }
}
process.exit(0);
