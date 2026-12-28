import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { chromium } from "playwright";
import { check, watchWorkerScope, seedWorkerProject, startFixture, openTasks, enableAgents, fail, firstLine, freePort, note, randomCode, readJsonLines } from "./lab-common.mjs";
import { FAKES, HERE, TMP, sleep, waitPortFree } from "./agents-reach-helpers.mjs";

export class Case {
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
    this.project = seedWorkerProject(this.home);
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
    watchWorkerScope(this.page);
    this.page.on("websocket", socket => socket.on("framereceived", ({ payload }) => {
      const text = String(payload);
      if (!text.includes('"workspace"')) return;
      try {
        const frames = JSON.parse(text.slice(text.indexOf("{"))).frames ?? [];
        const state = frames.find(frame => frame.topic === "workspace")?.data;
        if (state?.stamp) this.workspace = state;
      } catch { /* Ignore non-state messages. */ }
    }));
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
      if (text.includes("Default") && !text.includes("No Spaces assigned") && !text.includes("Loading Tyller")) return;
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
    return this.page.getByRole("complementary", { name: "Tasks", exact: true });
  }
  async openAgentsPanel() {
    const panel = this.panel();
    if (await panel.isVisible().catch(() => false)) return panel;
    if (this.workspace?.spaces.find(space => space.id === "default")?.root !== this.project) {
      await this.page.evaluate(args => globalThis.__TAURI_INTERNALS__.invoke("workspace_command", args), {
        base: this.workspace?.stamp, command: { kind: "setSpaceRoot", spaceId: "default", root: this.project },
      });
    }
    await enableAgents(this.page);
    return openTasks(this.page);
  }
  async startCoordinator(agent = "Codex") {
    await this.openAgentsPanel();
    await startFixture(this.page, agent);
  }
  async bodyText() {
    return this.page.locator("body").innerText().catch(() => "");
  }
  /** The panel is one page: the coordinator is on it, and it has no tabs. */
  async checkOnePage() {
    const panel = await this.openAgentsPanel();
    check("panel: Tasks and Sessions are available",
      (await panel.getByRole("button", { name: "Sessions", exact: true }).isVisible()) && (await panel.getByRole("tab").count()) === 0);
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
