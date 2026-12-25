#!/usr/bin/env node
// S5 of agent-reach-plan.md: stand-in agents end to end through the real host
// and /app in Chrome. Section 8 of the plan is the contract.
//
//   node scripts/app-lab/agents-reach.mjs --binary PATH [--web DIR] [--cli PATH]
//        [--case main|agy|exit|refused|slowstart|all] [--a] [--b] [--c] [--keep]
//   (the binary and web directory may also be given as the first two positional
//    arguments)
//
// The host is started as a headless test service: --remote-serve --bind loopback
// on its own free port, with a temporary HOME and XDG folders, a QA pairing code
// and TYLLER_QA_SPACE_IDS=default. Nothing outside the temporary folder is touched
// and ports 7681 / 8681 are never used. --web is the frontend source directory
// (with vite.config.ts) for a debug build; for a release build its page is
// embedded and --web may be omitted (or be the built dist directory).
//
// Switch A: the login shell puts wrong-tyller first on PATH (files/home profile).
// Switch B: the agent's own shell commands run under noconnect.py (connect EPERM).
// Switch C: foreign-daemon runs first with another address, token and pane.
// The fakes live in src-tauri/tests/fakes and are copied into the temporary
// fakebin. A token value is never printed or written to a log.

import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { chromium } from "playwright";
import { holdPort1420 } from "./dev-page.mjs";

const HERE = import.meta.dirname;
const REPO = path.resolve(HERE, "../..");
const FAKES = path.join(REPO, "src-tauri/tests/fakes");
const TMP = process.env.REACH_TMP || path.join(os.homedir(), "tmp");
const PAIR_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function fail(message) {
  console.log(`FAIL ${message}`);
  process.exitCode = 1;
  throw new Error(message);
}
function check(name, ok, detail = "") {
  console.log(`${ok ? "ok" : "FAIL"} ${name}${detail ? ` — ${detail}` : ""}`);
  if (!ok) {
    process.exitCode = 1;
    throw new Error(`${name}: ${detail}`);
  }
}
function note(text) {
  console.log(`note ${text}`);
}
function randomCode() {
  let out = "";
  for (const byte of randomBytes(6)) out += PAIR_ALPHABET[byte % PAIR_ALPHABET.length];
  return out;
}

function parseArgs(argv) {
  const options = { binary: null, web: null, cli: null, cases: ["all"], a: false, b: false, c: false, keep: false, port: null };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const value = (name) => {
      const eq = arg.indexOf("=");
      if (eq > 0) return arg.slice(eq + 1);
      if (i + 1 >= argv.length || argv[i + 1].startsWith("--")) fail(`${name} needs a value`);
      return argv[++i];
    };
    if (arg === "--binary" || arg.startsWith("--binary=")) options.binary = value("--binary");
    else if (arg === "--web" || arg.startsWith("--web=")) options.web = value("--web");
    else if (arg === "--cli" || arg.startsWith("--cli=")) options.cli = value("--cli");
    else if (arg === "--case" || arg.startsWith("--case=")) options.cases = value("--case").split(",").map((s) => s.trim()).filter(Boolean);
    else if (arg === "--a" || arg === "--condition=a" || arg === "--condition=A") options.a = true;
    else if (arg === "--b" || arg === "--condition=b" || arg === "--condition=B") options.b = true;
    else if (arg === "--c" || arg === "--condition=c" || arg === "--condition=C") options.c = true;
    else if (arg.startsWith("--condition=")) {
      const set = value("--condition").toUpperCase();
      if (set === "NONE") {}
      else if (/^[ABC,]+$/.test(set)) {
        options.a = options.a || set.includes("A");
        options.b = options.b || set.includes("B");
        options.c = options.c || set.includes("C");
      } else fail(`unknown condition ${set}`);
    } else if (arg === "--keep") options.keep = true;
    else if (arg === "--port" || arg.startsWith("--port=")) options.port = Number(value("--port"));
    else if (arg === "--help" || arg === "-h") {
      console.log("usage: agents-reach.mjs --binary PATH [--web DIR] [--case main|agy|exit|refused|slowstart|all] [--a] [--b] [--c]");
      process.exit(0);
    } else if (arg.startsWith("-")) fail(`unknown option ${arg}`);
    else if (!options.binary) options.binary = arg;
    else if (!options.web) options.web = arg;
    else fail(`unexpected argument ${arg}`);
  }
  if (process.env.REACH_FAKE_A && !["0", "false", ""].includes(process.env.REACH_FAKE_A.toLowerCase())) options.a = true;
  if (process.env.REACH_FAKE_B && !["0", "false", ""].includes(process.env.REACH_FAKE_B.toLowerCase())) options.b = true;
  if (process.env.REACH_FAKE_C && !["0", "false", ""].includes(process.env.REACH_FAKE_C.toLowerCase())) options.c = true;
  if (!options.binary) fail("--binary PATH is required (or the first positional argument)");
  options.binary = path.resolve(options.binary);
  if (!fs.existsSync(options.binary)) fail(`binary not found: ${options.binary}`);
  if (options.web) options.web = path.resolve(options.web);
  if (!options.cli) {
    const sibling = path.join(path.dirname(options.binary), "tyller-cli");
    if (fs.existsSync(sibling)) options.cli = sibling;
  }
  if (options.cli) options.cli = path.resolve(options.cli);
  if (!options.cli || !fs.existsSync(options.cli)) fail("tyller-cli not found next to the binary; pass --cli PATH");
  if (options.cases.includes("all")) options.cases = ["main", "agy", "exit", "refused", "slowstart"];
  return options;
}

/** S1's CLI verbs run before Tauri; the old binary panics on GTK instead. */
function detectNewHost(binary) {
  const env = { PATH: "/usr/bin:/bin", HOME: "/nonexistent-agents-reach", LANG: "C.UTF-8" };
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  const result = spawnSync(binary, ["agent", "list"], { env, encoding: "utf8", timeout: 8000 });
  const out = `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
  return /no_context|TYLLER_CONTROL_ADDR must be set/.test(out) && !/Gtk|GTK|GdkDisplay|gtk/i.test(out);
}

async function freePort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

async function portFree(port) {
  try {
    await fetch(`http://127.0.0.1:${port}/`, { signal: AbortSignal.timeout(500) });
    return false;
  } catch (error) {
    return error?.cause?.code === "ECONNREFUSED" || error?.code === "ECONNREFUSED" || true;
  }
}

async function waitPortFree(port, ms = 30_000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await portFree(port)) return;
    await sleep(500);
  }
  fail(`port ${port} on 127.0.0.1 is busy (another run owns it)`);
}

function readJsonLines(file) {
  if (!fs.existsSync(file)) return [];
  const lines = fs.readFileSync(file, "utf8").split("\n").filter(Boolean);
  const out = [];
  for (const line of lines) {
    try { out.push(JSON.parse(line)); } catch {}
  }
  return out;
}

function firstLine(text) {
  return String(text ?? "").split("\n").map((line) => line.trim()).find(Boolean)?.slice(0, 220) ?? "";
}

class Case {
  constructor(options, newHost, name) {
    this.options = options;
    this.newHost = newHost;
    this.name = name;
    this.root = path.join(TMP, `agents-reach-${process.pid}-${name}`);
    this.home = path.join(this.root, "home");
    this.logDir = path.join(this.home, "fake-agents");
    this.eventsFile = path.join(this.logDir, "events.jsonl");
    this.foreignLog = path.join(this.logDir, "foreign-received.jsonl");
    this.timer = null;
  }

  events() {
    return readJsonLines(this.eventsFile);
  }
  marker() {
    return fs.existsSync(path.join(this.home, "wrong-tyller.marker"));
  }
  foreignCalls() {
    return readJsonLines(this.foreignLog);
  }
  waitReturned(expected) {
    const returned = [];
    if (!fs.existsSync(this.logDir)) return null;
    for (const name of fs.readdirSync(this.logDir)) {
      if (!name.startsWith("wait-returned-") || !name.endsWith(".json")) continue;
      try {
        const value = JSON.parse(fs.readFileSync(path.join(this.logDir, name), "utf8"));
        if (!expected || expected.every((n) => value.names?.includes(n) && value.seen?.some((s) => s.name === n && s.report === true))) returned.push(value);
      } catch {}
    }
    return returned.at(-1) ?? null;
  }
  failure() {
    if (this.marker()) {
      let calls = "";
      try { calls = fs.readFileSync(path.join(this.home, "wrong-tyller.calls"), "utf8").split("\n").filter(Boolean)[0] ?? ""; } catch {}
      return { code: "A", reason: `the login shell ran wrong-tyller first on PATH${calls ? ` (${calls.slice(0, 120)})` : ""}` };
    }
    for (const entry of this.events()) {
      if (entry.event === "foreign-handoff") {
        return { code: "C", reason: `codex handed its ${entry.role} work to its shared process (foreign-daemon at ${entry.addr})` };
      }
      if (entry.event === "cli-failed") {
        const detail = `${entry.err ?? ""}\n${entry.out ?? ""}`;
        if (/Operation not permitted|EPERM/i.test(detail)) {
          return { code: "B", reason: `the agent's own command could not connect: ${firstLine(detail)}` };
        }
        if (/GdkDisplay|GTK|wrong-tyller/i.test(detail)) {
          return { code: "A", reason: `the agent's command reached wrong-tyller: ${firstLine(detail)}` };
        }
        return { code: "agent", reason: `${entry.agent} ${entry.label ?? "command"} failed (exit ${entry.code}): ${firstLine(detail)}` };
      }
      if (entry.event === "prompt_required") {
        return { code: "prompt", reason: `${entry.agent} would ask before ${entry.tool}: ${entry.why}` };
      }
      if (entry.event === "error" || entry.event === "tool-error" || entry.event === "mcp-error") {
        return { code: "agent", reason: `${entry.agent} ${entry.reason ?? entry.event}` };
      }
    }
    if (this.foreignCalls().length) {
      return { code: "C", reason: `foreign control server received ${this.foreignCalls().length} call(s)` };
    }
    return null;
  }
  async guard(label, read, ms) {
    const end = Date.now() + ms;
    for (;;) {
      const trouble = this.failure();
      if (trouble) fail(`${label}: condition ${trouble.code} — ${trouble.reason}`);
      const value = await read();
      if (value) return value;
      if (Date.now() > end) fail(`${label}: nothing after ${ms} ms (no condition marker)`);
      await sleep(200);
    }
  }

  writeSwitches(scenario, silent, exitAtOnce) {
    const dir = path.join(this.home, "reach-fake");
    fs.mkdirSync(dir, { recursive: true });
    for (const [name, on] of [["a", this.options.a], ["b", this.options.b], ["c", this.options.c]]) {
      if (on) fs.writeFileSync(path.join(dir, name), "1\n");
    }
    fs.writeFileSync(path.join(dir, "scenario"), `${scenario}\n`);
    if (silent) fs.writeFileSync(path.join(dir, "silent"), "1\n");
    if (exitAtOnce) fs.writeFileSync(path.join(dir, "exit"), "1\n");
  }

  prepare(scenario, { silent = false, exitAtOnce = false } = {}) {
    this.scenario = scenario;
    fs.rmSync(this.root, { recursive: true, force: true });
    for (const dir of [this.home, path.join(this.home, "fakebin"), path.join(this.home, "wrongbin"), this.logDir,
      ...["config", "data", "cache", "state", "run"].map((d) => path.join(this.root, "xdg", d))]) {
      fs.mkdirSync(dir, { recursive: true });
    }
    fs.chmodSync(path.join(this.root, "xdg", "run"), 0o700);
    // fakes: controllers (codex, claude, agy) read argv strictly; the helpers stay beside them
    const fakebin = path.join(this.home, "fakebin");
    for (const file of fs.readdirSync(FAKES)) {
      const target = path.join(fakebin, file);
      fs.copyFileSync(path.join(FAKES, file), target);
      if (["codex", "claude", "agy", "foreign-daemon", "noconnect.py", "wrong-tyller"].includes(file)) fs.chmodSync(target, 0o755);
    }
    // `tyller` on the login shell's PATH when A is off (A puts wrong-tyller first)
    const cliWrapper = path.join(fakebin, "tyller");
    fs.writeFileSync(cliWrapper, `#!/bin/sh\nexec ${JSON.stringify(this.options.cli)} "$@"\n`);
    fs.chmodSync(cliWrapper, 0o755);
    if (this.options.a) {
      const wrong = path.join(this.home, "wrongbin", "tyller");
      fs.copyFileSync(path.join(FAKES, "wrong-tyller"), wrong);
      fs.chmodSync(wrong, 0o755);
    }
    const pathValue = `${this.options.a ? `${path.join(this.home, "wrongbin")}:` : ""}${fakebin}:/usr/bin:/bin`;
    fs.writeFileSync(path.join(this.home, ".bash_profile"), `export PATH="${pathValue}"\n`);
    this.writeSwitches(scenario, silent, exitAtOnce);

    const env = {
      USER: process.env.USER || "dy",
      SHELL: "/bin/bash",
      LANG: "C.UTF-8",
      HOME: this.home,
      PATH: "/usr/bin:/bin",
      XDG_CONFIG_HOME: path.join(this.root, "xdg", "config"),
      XDG_DATA_HOME: path.join(this.root, "xdg", "data"),
      XDG_CACHE_HOME: path.join(this.root, "xdg", "cache"),
      XDG_STATE_HOME: path.join(this.root, "xdg", "state"),
      XDG_RUNTIME_DIR: path.join(this.root, "xdg", "run"),
      REACH_FAKE_A: this.options.a ? "1" : "0",
      REACH_FAKE_B: this.options.b ? "1" : "0",
      REACH_FAKE_C: this.options.c ? "1" : "0",
      REACH_FAKE_SCENARIO: scenario,
    };
    if (silent) env.REACH_FAKE_SILENT = "1";
    if (exitAtOnce) env.REACH_FAKE_EXIT = "1";
    this.env = env;
  }

  async startForeignDaemon() {
    const addr = `127.0.0.1:${await freePort()}`;
    const token = randomBytes(16).toString("hex");
    const pane = "9999";
    this.env.REACH_FOREIGN_ADDR = addr;
    this.env.REACH_FOREIGN_TOKEN = token;
    this.env.REACH_FOREIGN_PANE = pane;
    fs.writeFileSync(path.join(this.home, "reach-fake", "foreign.json"),
      JSON.stringify({ addr, token, pane }) + "\n", { mode: 0o600 });
    this.foreign = spawn(process.execPath, [path.join(this.home, "fakebin", "foreign-daemon")], {
      env: { ...this.env },
      stdio: "ignore",
      detached: true,
    });
    const ready = path.join(this.logDir, "foreign-ready");
    for (let i = 0; i < 100 && !fs.existsSync(ready); i++) await sleep(100);
    if (!fs.existsSync(ready)) fail("foreign-daemon did not start listening");
    note(`foreign-daemon on ${addr} (another token and pane)`);
  }

  /** The host's own window loads its page from 1420 and only then loads the
   * Spaces. Held here, the host stays up without Spaces until release(). */
  async startHeldFront() {
    let release;
    const released = new Promise((resolve) => (release = resolve));
    this.release = release;
    this.front = http.createServer(async (request, response) => {
      // This script's own fetch (Node) serves the browser page and is not held.
      if (request.headers["user-agent"] !== "node") await released;
      const upstream = http.request({
        host: "127.0.0.1", port: this.vitePort, path: request.url, method: request.method,
        headers: { ...request.headers, host: `127.0.0.1:${this.vitePort}` },
      }, (answer) => {
        response.writeHead(answer.statusCode, answer.headers);
        answer.pipe(response);
      });
      upstream.on("error", () => response.destroy());
      request.pipe(upstream);
    });
    await new Promise((resolve) => this.front.listen(1420, "127.0.0.1", resolve));
  }

  async startVite(port = 1420) {
    this.vitePort = port;
    const web = this.options.web;
    if (!web || !fs.existsSync(web)) return;
    let root = null;
    for (const candidate of [path.join(web, "vite.config.ts"), path.join(web, "vite.config.mjs")]) {
      if (fs.existsSync(candidate)) { root = web; break; }
    }
    if (!root) {
      for (const rel of ["web/vite.config.ts", "web/vite.config.mjs"]) {
        const candidate = path.join(web, rel);
        if (fs.existsSync(candidate)) { root = path.dirname(candidate); break; }
      }
    }
    if (!root) {
      if (fs.existsSync(path.join(web, "index.html"))) {
        this.staticDir = web;
        note(`web page served statically from ${web}`);
      }
      return;
    }
    await waitPortFree(port);
    this.vite = spawn(process.execPath, [path.join(HERE, "dev-page.mjs"), root, String(port)], {
      cwd: root,
      env: { ...this.env, PATH: "/usr/bin:/bin", ...(process.env.TYLLER_VITE_CACHE && { TYLLER_VITE_CACHE: process.env.TYLLER_VITE_CACHE }) },
      stdio: ["ignore", "pipe", "pipe"],
      detached: true,
    });
    let viteLog = "";
    this.vite.stdout.on("data", (chunk) => (viteLog += chunk));
    this.vite.stderr.on("data", (chunk) => (viteLog += chunk));
    const end = Date.now() + 60_000;
    for (;;) {
      try {
        const response = await fetch(`http://127.0.0.1:${port}/index.html`, { signal: AbortSignal.timeout(1000) });
        if (response.ok) break;
      } catch {}
      if (Date.now() > end) fail(`vite did not start: ${viteLog.slice(-300)}`);
      await sleep(300);
    }
    this.viteRoot = root;
    note(`vite serving ${root} on 127.0.0.1:${port}`);
  }

  async startApp() {
    this.port = this.options.port || (await freePort());
    this.code = randomCode();
    this.env.TYLLER_QA_PAIRING_CODE = this.code;
    this.env.TYLLER_QA_SPACE_IDS = "default";
    const log = fs.openSync(path.join(this.root, "app.log"), "w");
    this.app = spawn("/usr/bin/xvfb-run", ["-a", "-s", "-screen 0 1440x900x24", this.options.binary,
      "--remote-serve", "--bind", "loopback", "--port", String(this.port), "--no-https"], {
      cwd: this.home,
      env: this.env,
      stdio: ["ignore", log, log],
      detached: true,
    });
    fs.closeSync(log);
    const base = `http://127.0.0.1:${this.port}`;
    const end = Date.now() + 30_000;
    for (;;) {
      try {
        const response = await fetch(`${base}/api/me`, { signal: AbortSignal.timeout(1000) });
        if (response.status) break;
      } catch {}
      if (Date.now() > end) fail(`host did not answer on port ${this.port}: ${this.appLogTail()}`);
      await sleep(300);
    }
    this.base = base;
    note(`host on ${base} (pid ${this.app.pid})`);
  }

  appLogTail() {
    try {
      return fs.readFileSync(path.join(this.root, "app.log"), "utf8").split("\n")
        .filter((line) => line && !/pair=|PAIRING|pairing code/i.test(line))
        .slice(-6).join(" | ").slice(0, 500);
    } catch {
      return "";
    }
  }

  async installRoutes(page) {
    if (this.staticDir) {
      const dir = this.staticDir;
      await page.route(`${this.base}/**`, async (route) => {
        const url = new URL(route.request().url());
        if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/app/remote-runtime.js")) return route.continue();
        let file;
        if (url.pathname === "/app/" || url.pathname === "/app" || url.pathname === "/app/index.html") {
          file = path.join(dir, "index.html");
          if (!fs.existsSync(file)) file = path.join(dir, "web-index.html");
          if (!fs.existsSync(file)) return route.continue();
          const html = fs.readFileSync(file, "utf8").replace("<head>", '<head><script type="module" src="/app/remote-runtime.js"></script>');
          return route.fulfill({ contentType: "text/html; charset=utf-8", body: html });
        }
        file = path.join(dir, url.pathname.replace(/^\/app\//, "/").replace(/^\//, ""));
        if (fs.existsSync(file) && fs.statSync(file).isFile()) {
          const ext = path.extname(file);
          const type = { ".js": "text/javascript", ".css": "text/css", ".html": "text/html", ".svg": "image/svg+xml", ".png": "image/png", ".woff2": "font/woff2" }[ext] ?? "application/octet-stream";
          return route.fulfill({ contentType: type, body: fs.readFileSync(file) });
        }
        return route.continue();
      });
      return;
    }
    if (!this.viteRoot) return;
    await page.route(`${this.base}/**`, async (route) => {
      const url = new URL(route.request().url());
      const index = url.pathname === "/app/" || url.pathname === "/app";
      if (url.pathname.startsWith("/api/") || (url.pathname.startsWith("/app/") && !index)) return route.continue();
      const response = await fetch(`http://127.0.0.1:1420${index ? "/index.html" : url.pathname + url.search}`);
      if (index) {
        const html = (await response.text()).replace("<head>", '<head><script type="module" src="/src/web/runtime/main.ts"></script>');
        return route.fulfill({ contentType: "text/html; charset=utf-8", body: html });
      }
      return route.fulfill({ status: response.status, contentType: response.headers.get("content-type") || "application/octet-stream", body: Buffer.from(await response.arrayBuffer()) });
    });
  }

  async openBrowser(waitForSpace = true) {
    this.browser = await chromium.launch({
      executablePath: process.env.CHROME_PATH || "/usr/bin/google-chrome",
      args: ["--no-sandbox", "--disable-features=LocalNetworkAccessChecks,LocalNetworkAccessChecksWebSockets"],
    });
    this.context = await this.browser.newContext({ viewport: { width: 1440, height: 900 } });
    this.page = await this.context.newPage();
    this.page.setDefaultTimeout(15_000);
    this.pageErrors = [];
    this.page.on("pageerror", (error) => this.pageErrors.push(error.message));
    await this.installRoutes(this.page);
    await this.page.goto(`${this.base}/api/me`).catch(() => {});
    const status = await this.page.evaluate(async ({ code, deviceName }) => {
      const response = await fetch("/api/pair", {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-Tyller-Remote": "1" },
        body: JSON.stringify({ code, deviceName }),
      });
      return response.status;
    }, { code: this.code, deviceName: "agents-reach" });
    if (!(status >= 200 && status < 300)) fail(`pairing answered ${status}`);
    await sleep(2500);
    await this.page.goto(`${this.base}/app/`);
    if (!waitForSpace) return;
    const end = Date.now() + 60_000;
    for (;;) {
      const text = await this.page.locator("body").innerText().catch(() => "");
      if (text.includes("Agents") && !text.includes("No Spaces assigned") && !text.includes("Loading Tyller")) return;
      if (text.includes("No Spaces assigned")) {
        const retry = this.page.getByRole("button", { name: "Retry" });
        if (await retry.isVisible().catch(() => false)) await retry.click().catch(() => {});
        else await this.page.reload().catch(() => {});
      }
      if (Date.now() > end) fail(`/app did not show its Space: ${text.slice(0, 160)}`);
      await sleep(700);
    }
  }

  panel() {
    return this.page.getByRole("complementary", { name: "Agents", exact: true });
  }
  async openAgentsPanel() {
    const panel = this.panel();
    if (await panel.isVisible().catch(() => false)) return panel;
    await this.page.locator("button[title=Agents][aria-expanded]").first().click();
    await panel.waitFor({ timeout: 8000 });
    return panel;
  }
  async startCoordinator(agent = "Codex") {
    const panel = await this.openAgentsPanel();
    await panel.getByLabel("Coordinator agent").click();
    await this.page.getByRole("option", { name: agent, exact: true }).click();
    await panel.getByRole("button", { name: "Start", exact: true }).click();
  }
  async bodyText() {
    return this.page.locator("body").innerText().catch(() => "");
  }
  /** The panel is one page: the coordinator is on it, and it has no tabs. */
  async checkOnePage() {
    const panel = await this.openAgentsPanel();
    check("panel: one page with the coordinator, no tabs",
      (await panel.getByRole("region", { name: "Coordinator", exact: true }).isVisible()) && (await panel.getByRole("tab").count()) === 0);
  }

  async stop() {
    try { await this.browser?.close(); } catch {}
    this.front?.close();
    this.front?.closeAllConnections();
    for (const child of [this.vite, this.foreign, this.app]) {
      if (!child?.pid) continue;
      try { process.kill(-child.pid, "SIGTERM"); } catch { try { child.kill("SIGTERM"); } catch {} }
    }
    await sleep(800);
    for (const child of [this.vite, this.foreign, this.app]) {
      if (!child?.pid) continue;
      try { process.kill(-child.pid, "SIGKILL"); } catch { try { child.kill("SIGKILL"); } catch {} }
    }
    if (!this.options.keep) fs.rmSync(this.root, { recursive: true, force: true });
    else note(`kept ${this.root}`);
  }
}

function expectedNames(scenario) {
  return scenario === "one" ? ["helper"] : ["backend", "tests"];
}

async function waitForApproval(caseLabel, run, count) {
  const bar = run.page.getByRole("region", { name: "Approval", exact: true });
  const word = count === 1 ? "worker" : "workers";
  await run.guard(`${caseLabel}: the coordinator wants ${count} ${word}`, async () => {
    if (!(await bar.isVisible().catch(() => false))) return null;
    const text = (await bar.innerText().catch(() => "")).replace(/\s+/g, " ");
    return text.includes(`wants ${count} ${word}`) || text.includes(`wants ${count}`) ? text : null;
  }, 30_000);
  const approve = bar.getByRole("button", { name: `Approve ${count}`, exact: true });
  await approve.click();
  await sleep(2500);
  // A changed proposal asks once more; one more click is harmless.
  if (!run.waitReturned(null) && await approve.isVisible().catch(() => false)) await approve.click().catch(() => {});
  await run.guard(`${caseLabel}: the coordinator's wait returns after both report`,
    async () => run.waitReturned(expectedNames(run.scenario)), 60_000);
}

async function mainFlow(options, newHost, run) {
  run.prepare("two");
  if (options.c) await run.startForeignDaemon();
  await run.startVite();
  await run.startApp();
  await run.openBrowser();
  await run.startCoordinator("Codex");

  await waitForApproval("main", run, 2);

  const events = run.events();
  const coordinatorStart = events.find((e) => e.agent === "codex" && e.event === "started" && e.role === "coordinator");
  check("main: the coordinator started", !!coordinatorStart, JSON.stringify(coordinatorStart ?? {}).slice(0, 200));
  const expectedMode = newHost ? "mcp" : "cli";
  check(`main: the coordinator reached Tyller over ${expectedMode}`, coordinatorStart.mode === expectedMode, coordinatorStart.mode);
  if (newHost) {
    const listed = events.find((e) => e.event === "mcp-tools" && e.role === "coordinator");
    const tools = listed?.tools ?? [];
    check("main: the coordinator listed the agent tools", tools.includes("agent_spawn") && tools.includes("agent_wait"), tools.join(","));
  }
  check("main: the coordinator proposed two workers", events.filter((e) => e.event === "proposed" && e.role === "coordinator").length === 2,
    events.filter((e) => e.event === "proposed").map((e) => e.name).join(","));

  const reported = events.filter((e) => e.event === "reported" && e.role === "worker");
  check("main: both workers reported", reported.length === 2 && ["Fix the import.", "Add tests."].every((task) => reported.some((e) => e.task === task)),
    reported.map((e) => `${e.agent}:${e.task}:${e.via}`).join(" | "));
  const workerModes = events.filter((e) => e.event === "started" && e.role === "worker").map((e) => `${e.agent}=${e.mode}`);
  note(`workers: ${workerModes.join(", ")}`);

  const returned = run.waitReturned(["backend", "tests"]);
  check("main: agent_wait returned after both reports", !!returned && returned.seen.filter((s) => s.report).length === 2,
    JSON.stringify(returned?.seen ?? []).slice(0, 200));
  check("main: no tool asked the person", !events.some((e) => e.event === "prompt_required"),
    events.filter((e) => e.event === "prompt_required").map((e) => e.tool).join(","));
  check("main: wrong-tyller never ran", !run.marker());
  check("main: the foreign control server received nothing", run.foreignCalls().length === 0, JSON.stringify(run.foreignCalls()));
  const starts = events.filter((e) => e.event === "started");
  check("main: each start has its full-access option", starts.length > 0 && starts.every((e) => e.fullAccess), starts.map((e) => `${e.agent}=${e.fullAccess}`).join(","));
  check("main: no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}

async function agyFlow(options, newHost, run) {
  run.prepare("one");
  if (options.c) await run.startForeignDaemon();
  await run.startVite();
  await run.startApp();
  await run.openBrowser();
  await run.startCoordinator("Codex");

  await waitForApproval("agy", run, 1);

  const events = run.events();
  const reported = events.find((e) => e.event === "reported" && e.agent === "agy");
  check("agy: the agy worker reported through the CLI", reported?.via === "cli" && reported?.task === "Change the icon.", JSON.stringify(reported ?? {}).slice(0, 200));
  const started = events.find((e) => e.event === "started" && e.agent === "agy");
  check("agy: the agy worker ran without MCP arguments", started?.mode === "cli", JSON.stringify(started ?? {}).slice(0, 200));
  const returned = run.waitReturned(["helper"]);
  check("agy: the coordinator's wait returned", !!returned, JSON.stringify(returned?.seen ?? []).slice(0, 200));
  check("agy: wrong-tyller never ran", !run.marker());
  if (options.c) check("agy: the foreign control server received nothing", run.foreignCalls().length === 0);
}

async function exitFlow(newHost, run) {
  if (!newHost) {
    note("exit case: skipped on a host without the reach notice (pre-S4)");
    return;
  }
  run.prepare("two", { exitAtOnce: true });
  await run.startVite();
  await run.startApp();
  await run.openBrowser();
  await run.startCoordinator("Codex");
  let sentence = null;
  const end = Date.now() + 25_000;
  for (;;) {
    const text = await run.bodyText();
    const line = text.split("\n").map((part) => part.trim()).find((part) => part.includes("stopped right after it started"));
    if (line) { sentence = line; break; }
    if (Date.now() > end) break;
    await sleep(500);
  }
  check("exit: the panel shows the early-exit sentence", !!sentence, sentence ?? "");
  check("exit: the fake agent exited at once", run.events().some((e) => e.event === "exit-at-once"));
}

async function refusedFlow(newHost, run) {
  if (!newHost) {
    note("refused case: skipped on a host without the reach notice (pre-S4)");
    return;
  }
  run.prepare("two", { silent: true });
  await run.startVite();
  await run.startApp();
  await run.openBrowser();
  await run.startCoordinator("Codex");
  let sentence = null;
  const end = Date.now() + 80_000;
  const wanted = "This agent has not connected to Tyller.";
  for (;;) {
    const text = await run.bodyText();
    const line = text.split("\n").map((part) => part.trim()).find((part) => part.includes(wanted));
    if (line) { sentence = line; break; }
    if (Date.now() > end) break;
    await sleep(1000);
  }
  check("refused: the panel shows the not-connected sentence", !!sentence && sentence.includes("Answer any question in its terminal"), sentence ?? "");
}

/** A page that opens before the host loaded its Spaces waits, and then opens
 * by itself. "No Spaces assigned" there is wrong and stays until a click. */
async function slowstartFlow(run) {
  run.prepare("two");
  await run.startVite(1421);
  if (!run.viteRoot) return note("slowstart: skipped, needs the web sources (--web)");
  await run.startHeldFront();
  await run.startApp();
  await run.openBrowser(false);
  const text = () => run.page.locator("body").innerText().catch(() => "");
  const me = () => run.page.evaluate(async () => (await (await fetch("/api/me")).json()).assigned);
  await sleep(4000);
  const early = await text();
  check("slowstart: the page does not say No Spaces assigned while they load", !early.includes("No Spaces assigned"), early.replace(/\s+/g, " ").slice(0, 120));
  check("slowstart: /api/me does not say unassigned while they load", (await me()) !== false);
  run.release();
  const end = Date.now() + 40_000;
  while (!(await run.page.locator("button[title=Agents][aria-expanded]").first().isVisible().catch(() => false))) {
    if (Date.now() > end) fail(`slowstart: the page did not open by itself: ${(await text()).slice(0, 160)}`);
    await sleep(200);
  }
  check("slowstart: the page opened by itself once the Spaces were loaded", true);
  check("slowstart: no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}

async function runCase(name, options, newHost) {
  const run = new Case(options, newHost, name);
  console.log(`== case ${name} (binary ${options.binary}, switches A=${options.a} B=${options.b} C=${options.c}, newHost=${newHost})`);
  try {
    if (name === "main") await mainFlow(options, newHost, run);
    else if (name === "agy") await agyFlow(options, newHost, run);
    else if (name === "exit") await exitFlow(newHost, run);
    else if (name === "refused") await refusedFlow(newHost, run);
    else if (name === "slowstart") await slowstartFlow(run);
    else fail(`unknown case ${name}`);
    if (name === "main" || name === "agy") await run.checkOnePage();
    console.log(`PASS case ${name}`);
  } catch (error) {
    console.log(`FAIL case ${name}: ${error.message}`);
    if (run.pageErrors?.length) console.log(`note page errors: ${run.pageErrors.slice(0, 2).join(" | ")}`);
    if (run.root && fs.existsSync(path.join(run.root, "app.log"))) note(`host log: ${run.appLogTail()}`);
    throw error;
  } finally {
    await run.stop();
  }
}

const options = parseArgs(process.argv.slice(2));
const newHost = detectNewHost(options.binary);
console.log(`agents-reach: binary ${options.binary}`);
console.log(`agents-reach: cli ${options.cli}`);
console.log(`agents-reach: web ${options.web ?? "(embedded)"}; newHost=${newHost}; cases=${options.cases.join(",")}; switches A=${options.a} B=${options.b} C=${options.c}`);

try {
  if (options.web && fs.existsSync(options.web)) await holdPort1420({ note });
  for (const name of options.cases) await runCase(name, options, newHost);
  console.log("ALL PASS");
} catch {
  console.log("FAILED");
  process.exitCode = 1;
}
