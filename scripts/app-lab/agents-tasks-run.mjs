import { seedWorkerProject, watchWorkerScope } from "./lab-common.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
import { chromium } from "playwright";
import { holdPort1420 } from "./dev-page.mjs";
import { prepareInstall } from "./install-flow.mjs";
import { prepareWalk } from "./groups-walk.mjs";
import { prepareSwitch } from "./switch-flow.mjs";
import { enableAgents, fail, freePort, note, portFree, randomCode, readJsonLines } from "./lab-common.mjs";
import {
  BASE_ID,
  CUSTOM_ID,
  FAKES,
  HERE,
  PLAIN_HOST,
  TMP,
  sleep,
  waitPortFree,
} from "./agents-tasks-helpers.mjs";
import { panelMethods } from "./agents-tasks-panel.mjs";

export class Run {
  constructor(options) {
    this.options = options;
    this.root = path.join(TMP, `agents-tasks-${process.pid}`);
    this.home = path.join(this.root, "home");
    this.logDir = path.join(this.home, "fake-agents");
    this.eventsFile = path.join(this.logDir, "events.jsonl");
    this.children = [];
    this.pageErrors = [];
    this.workspaceFrames = [];
    this.pageLabels = new WeakMap();
    this.wireErrors = [];
    this.base = null;
    this.port = options.port;
    this.code = randomCode();
  }

  events() {
    return readJsonLines(this.eventsFile);
  }

  async wait(label, ms, read) {
    const end = Date.now() + ms;
    let last = "";
    for (;;) {
      try {
        const value = await read();
        if (value) return value;
      } catch (error) {
        last = error?.message ?? String(error);
      }
      if (Date.now() > end) fail(`${label}: ${last || `nothing after ${ms} ms`}`);
      await sleep(100);
    }
  }

  /** Lets the stand-in coordinator go on (see gate() in fake_agent.mjs). */
  open(name) {
    fs.writeFileSync(path.join(this.home, "reach-fake", `go-${name}`), "");
  }

  waitEvent(label, predicate, ms = 30_000) {
    return this.wait(label, ms, async () => this.events().find(predicate) ?? null);
  }

  prepare() {
    fs.rmSync(this.root, { recursive: true, force: true });
    for (const dir of [this.home, path.join(this.home, "fakebin"), this.logDir,
      ...["config", "data", "cache", "state", "run"].map((d) => path.join(this.root, "xdg", d))]) {
      fs.mkdirSync(dir, { recursive: true });
    }
    fs.chmodSync(path.join(this.root, "xdg", "run"), 0o700);
    this.project = seedWorkerProject(this.home);
    const fakebin = path.join(this.home, "fakebin");
    for (const file of fs.readdirSync(FAKES)) {
      const target = path.join(fakebin, file);
      fs.copyFileSync(path.join(FAKES, file), target);
      if (["codex", "claude", "agy", "opencode", "kilo", "foreign-daemon", "noconnect.py", "wrong-tyller", "freebuff-auth"].includes(file)) fs.chmodSync(target, 0o755);
    }
    const cliWrapper = path.join(fakebin, "tyller");
    fs.writeFileSync(cliWrapper, `#!/bin/sh\nexec ${JSON.stringify(this.options.cli)} "$@"\n`);
    fs.chmodSync(cliWrapper, 0o755);
    fs.writeFileSync(path.join(this.home, ".bash_profile"), `export PATH="${fakebin}:/usr/bin:/bin"\n`);
    if (this.options.case === "names") {
      const command = path.join(fakebin, "commandcode");
      // Tyller starts this program with the options that stop its questions, also as a custom agent.
      fs.writeFileSync(command, `#!/bin/sh
[ "$1 $2 $3" = "--trust --yolo --skip-onboarding" ] || { echo "commandcode: started without its options: $*" >&2; exit 2; }
shift 3
exec "$(dirname "$0")/claude" "$@"
`);
      fs.chmodSync(command, 0o755);
      // A build has either identifier, and with it either folder.
      for (const id of ["io.github.mahdyarief.tyller", BASE_ID]) {
        const data = path.join(this.root, "xdg/data", id);
        fs.mkdirSync(data, { recursive: true });
        fs.writeFileSync(path.join(data, "tyller-settings.json"), JSON.stringify({ cliAgents: { stored: { custom: [
          { id: CUSTOM_ID, label: "Command Code", command, brief: { kind: "argument" } },
        ] } } }));
      }
    }
    const asked = {
      // These cases show the paste by hand, so their agent is set to it.
      freebuff: { freebuff: { brief: { kind: "manual" } } },
      monitor: { freebuff: { brief: { kind: "manual" } } },
      // The real program keeps its own permission questions.
      "brief-real": { claude: { workers: "ask" } },
      "split-real": { claude: { workers: "ask" } },
    }[this.options.case];
    if (asked) {
      for (const id of ["io.github.mahdyarief.tyller", BASE_ID]) {
        const data = path.join(this.root, "xdg/data", id);
        fs.mkdirSync(data, { recursive: true });
        fs.writeFileSync(path.join(data, "tyller-settings.json"), JSON.stringify({ cliAgents: { stored: { overrides: asked } } }));
      }
    }
    const switches = path.join(this.home, "reach-fake");
    fs.mkdirSync(switches, { recursive: true });
    fs.writeFileSync(path.join(switches, "scenario"), `${this.options.case}\n`);
    this.env = {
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
      REACH_FAKE_A: "0",
      REACH_FAKE_B: "0",
      REACH_FAKE_C: "0",
      REACH_FAKE_SCENARIO: this.options.case,
    };
    if (this.options.case.endsWith("-real")) {
      // The real program with the login of this computer. With the folders of this run
      // it would move its own launcher into them, so it gets none, and no updates.
      const real = process.env.BRIEF_REAL_CLAUDE || fail("BRIEF_REAL_CLAUDE is the path of the real program");
      const hook = (event) => [{ hooks: [{ type: "command", command: `"$TYLLER_CLI" hook claude ${event}` }] }];
      const settings = JSON.stringify({ hooks: Object.fromEntries(["SessionStart", "UserPromptSubmit", "Stop"].map((name) => [name, hook(name)])) });
      fs.writeFileSync(path.join(this.root, "claude-settings.json"), settings);
      fs.rmSync(path.join(fakebin, "claude"));
      fs.writeFileSync(path.join(fakebin, "claude"), `#!/bin/sh\nunset XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME\nexport HOME=${JSON.stringify(os.homedir())} DISABLE_AUTOUPDATER=1 DISABLE_INSTALLATION_CHECKS=1\nexec ${JSON.stringify(real)} --setting-sources project --settings ${JSON.stringify(path.join(this.root, "claude-settings.json"))} --model haiku --permission-mode acceptEdits --disallowedTools=Bash "$@"\n`, { mode: 0o755 });
    }
    if (this.options.case === "install") prepareInstall(this, fakebin);
    if (this.options.case === "switch") prepareSwitch(fakebin);
    if (this.options.case.startsWith("groups-walk")) prepareWalk(this, BASE_ID);
  }

  async startVite() {
    const web = this.options.web;
    if (!web || !fs.existsSync(web)) return;
    let root = null;
    for (const candidate of [path.join(web, "vite.config.ts"), path.join(web, "vite.config.mjs")]) {
      if (fs.existsSync(candidate)) { root = web; break; }
    }
    if (!root) return;
    await holdPort1420({ note });
    this.vite = spawn(process.execPath, [path.join(HERE, "dev-page.mjs"), root, "1420"], {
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
        const response = await fetch("http://127.0.0.1:1420/index.html", { signal: AbortSignal.timeout(1000) });
        if (response.ok) break;
      } catch {}
      if (Date.now() > end) fail(`vite did not start: ${viteLog.slice(-300)}`);
      await sleep(300);
    }
    this.viteRoot = root;
    note(`vite serving ${root} on 127.0.0.1:1420`);
  }

  async startApp({ binary = this.options.binary, web = true, root = this.root, env = this.env, label = "app" } = {}) {
    if (!this.port) this.port = await freePort();
    const childEnv = { ...env, TYLLER_QA_PAIRING_CODE: this.code, TYLLER_QA_SPACE_IDS: "default" };
    const logPath = path.join(this.root, `${label}.log`);
    const log = fs.openSync(logPath, "w");
    const args = ["--remote-serve", "--bind", "loopback", "--port", String(this.port), "--no-https", ...(["freebuff", "approval", "approval-cli", "approval-space"].includes(this.options.case) ? ["--public-host", PLAIN_HOST] : [])];
    const app = spawn("/usr/bin/xvfb-run", ["-a", "-s", "-screen 0 1440x900x24", binary, ...args], {
      cwd: env.HOME,
      env: childEnv,
      stdio: ["ignore", log, log],
      detached: true,
    });
    fs.closeSync(log);
    this.children.push(app);
    this.app = app;
    this.appLog = logPath;
    this.webMode = web;
    this.workspaceFrames = []; // frames of an earlier host say nothing about this one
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
    note(`host ${label} on ${base} (pid ${app.pid})`);
  }

  appLogTail() {
    try {
      return fs.readFileSync(this.appLog, "utf8").split("\n")
        .filter((line) => line && !/pair=|PAIRING|pairing code/i.test(line))
        .slice(-6).join(" | ").slice(0, 500);
    } catch {
      return "";
    }
  }

  async stopApp() {
    if (!this.app?.pid) return;
    try { process.kill(-this.app.pid, "SIGTERM"); } catch { try { this.app.kill("SIGTERM"); } catch {} }
    for (let i = 0; i < 40 && !(await portFree(this.port)); i++) await sleep(250);
    if (!(await portFree(this.port))) {
      try { process.kill(-this.app.pid, "SIGKILL"); } catch { try { this.app.kill("SIGKILL"); } catch {} }
      await waitPortFree(this.port, 10_000);
    }
    this.app = null;
    this.base = null;
  }

  async installRoutes(page, web) {
    if (!web || !this.viteRoot) return;
    await page.route(`${this.base}/**`, async (route) => {
      const url = new URL(route.request().url());
      const index = url.pathname === "/app/" || url.pathname === "/app";
      if (url.pathname.startsWith("/api/") || (url.pathname.startsWith("/app/") && !index)) return route.continue();
      // Vite refuses a file of a linked node_modules, and no terminal draws.
      if (/^\/@fs\/.*\/ghostty[^/]*\.wasm$/.test(url.pathname)) {
        return route.fulfill({ contentType: "application/wasm", body: fs.readFileSync(url.pathname.slice(4)) });
      }
      const response = await fetch(`http://127.0.0.1:1420${index ? "/index.html" : url.pathname + url.search}`);
      if (index) {
        const html = (await response.text()).replace("<head>", '<head><script type="module" src="/src/web/runtime/main.ts"></script>');
        return route.fulfill({ contentType: "text/html; charset=utf-8", body: html });
      }
      return route.fulfill({
        status: response.status,
        contentType: response.headers.get("content-type") || "application/octet-stream",
        body: Buffer.from(await response.arrayBuffer()),
      });
    });
  }

  async waitAppReady(page, label) {
    const tag = this.pageLabels.get(page);
    const end = Date.now() + 60_000;
    for (;;) {
      const text = await page.locator("body").innerText().catch(() => "");
      const frame = this.workspaceFrames.findLast((entry) => entry.label === tag);
      if (frame?.activeId && !text.includes("No Spaces assigned") && !text.includes("Loading Tyller")) return;
      if (text.includes("No Spaces assigned")) await page.reload().catch(() => {});
      if (Date.now() > end) fail(`${label}: /app did not show its Space: ${text.slice(0, 160)}`);
      await sleep(400);
    }
  }

  newContext(width, height, touch, label) {
    this.browser = this.browser ?? null;
    return this.browser.newContext(
      touch ? { viewport: { width, height }, hasTouch: true, isMobile: true } : { viewport: { width, height } },
    ).then((context) => ({ context, label }));
  }

  async openWindows() {
    this.browser = await chromium.launch({
      executablePath: process.env.CHROME_PATH || "/usr/bin/google-chrome",
      args: ["--no-sandbox", "--disable-features=LocalNetworkAccessChecks,LocalNetworkAccessChecksWebSockets", `--host-resolver-rules=MAP ${PLAIN_HOST} 127.0.0.1`],
    });
    const wideContext = await this.browser.newContext({ viewport: { width: 1440, height: 900 } });
    const narrowContext = await this.browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
    this.contexts = { wide: wideContext, narrow: narrowContext };
    const wide = await this.newPage(wideContext, "wide");
    await wide.goto(`${this.base}/api/me`).catch(() => {});
    const status = await wide.evaluate(async ({ code }) => {
      const response = await fetch("/api/pair", {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-Tyller-Remote": "1" },
        body: JSON.stringify({ code, deviceName: "agents-tasks-wide" }),
      });
      return response.status;
    }, { code: this.code });
    if (!(status >= 200 && status < 300)) fail(`pairing answered ${status}`);
    await sleep(2000);
    await wide.goto(`${this.base}/app/`);
    await this.waitAppReady(wide, "wide");
    // The narrow window shares the paired device cookie (one pairing code).
    await narrowContext.addCookies(await wideContext.cookies());
    const narrow = await this.newPage(narrowContext, "narrow");
    await narrow.goto(`${this.base}/app/`);
    await this.waitAppReady(narrow, "narrow");
    this.wide = wide;
    this.narrow = narrow;
    await this.alignWindows(wide, narrow);
    const setup = await this.invokeWithStamp(wide, "wide", "workspace_command", {
      command: { kind: "setSpaceRoot", spaceId: "default", root: this.project },
    });
    if (!setup.ok) throw new Error(setup.error);
    await enableAgents(wide);
  }

  /** Both /app windows show the Default Space, which has the tasks. A page
   * may create a Space of its own, and a page that hosts Spaces only shows
   * those: the wide window hosts them all, then both select Default. */
  async alignWindows(wide, narrow, wideTag = "wide", narrowTag = "narrow") {
    const target = "default";
    const latest = (tag) => this.workspaceFrames.findLast((entry) => entry.label === tag && entry.activeId);
    const aligned = () => latest(wideTag)?.activeId === target && latest(narrowTag)?.activeId === target;
    await this.wait("workspace frames of both windows", 15_000, async () => latest(wideTag) && latest(narrowTag));
    const wideLabel = await wide.evaluate(() => globalThis.__TAURI_INTERNALS__.metadata.currentWindow.label);
    await this.wait("both windows on the Default Space", 30_000, async () => {
      if (aligned()) {
        // A Space that a page still creates for itself would move it away.
        await sleep(1000);
        if (aligned()) return true;
      }
      for (const space of latest(wideTag).spaces.filter((entry) => entry.view !== wideLabel)) {
        const moved = await this.invokeWithStamp(wide, wideTag, "workspace_set_space_view", { spaceId: space.id });
        if (moved.error) throw new Error(`hosting Space ${space.name} in the wide window: ${moved.error}`);
      }
      for (const [page, tag] of [[narrow, narrowTag], [wide, wideTag]]) {
        const selected = await this.selectSpace(page, tag, target);
        if (selected.error) throw new Error(`selecting the Space in ${tag}: ${selected.error}`);
      }
      await sleep(500);
      return null;
    });
    note(`both windows on the Default Space (${wideTag}, ${narrowTag})`);
  }

  async invokeWithStamp(page, label, name, args) {
    for (let attempt = 0; attempt < 8; attempt++) {
      const frame = [...this.workspaceFrames].reverse().find((entry) => entry.label === label);
      const stamp = frame?.stamp;
      if (!stamp) return { error: "no workspace stamp yet" };
      const result = await page.evaluate(async ({ id, base, cmd }) => {
        const inv = globalThis.__TAURI_INTERNALS__?.invoke;
        if (!inv) return { error: "no invoke" };
        try {
          const label = globalThis.__TAURI_INTERNALS__.metadata.currentWindow.label;
          const params = { ...id.args, base };
          if (cmd === "workspace_set_space_view") params.label = label;
          const value = await inv(cmd, params);
          return { ok: true, value };
        } catch (error) {
          return { error: error?.message ?? String(error) };
        }
      }, { id: { args }, base: stamp, cmd: name });
      if (result.ok) return result;
      if (!/stale|revision|base/i.test(result.error ?? "")) return result;
      await sleep(400);
    }
    return { error: "stale base after retries" };
  }

  /** Session-local switchSpace, for a page that hosts no Space of its own. */
  selectSpace(page, label, spaceId) {
    return this.invokeWithStamp(page, label, "workspace_command", { command: { kind: "switchSpace", spaceId } });
  }

  /** The page also reloads by itself once a restarted host answers; that ends this reload. */
  async reload(page) {
    await page.reload().catch((error) => {
      if (!/ERR_ABORTED/.test(error.message)) throw error;
    });
  }

  async newPage(context, label) {
    const page = await context.newPage();
    watchWorkerScope(page);
    this.pageLabels.set(page, label);
    page.setDefaultTimeout(15_000);
    page.on("pageerror", (error) => this.pageErrors.push(`${label}: ${error.message}`));
    page.on("websocket", (ws) => {
      ws.on("framereceived", (frame) => {
        const raw = typeof frame === "string"
          ? frame
          : Buffer.isBuffer(frame) ? frame.toString("utf8")
          : frame && frame.payload ? Buffer.from(frame.payload).toString("utf8")
          : String(frame);
        const start = raw.indexOf("{");
        if (start < 0) return;
        try {
          const message = JSON.parse(raw.slice(start));
          if (typeof message.code === "string" && typeof message.message === "string") {
            this.wireErrors.push({ at: Date.now(), code: message.code, message: message.message });
            return;
          }
          const workspace = (message.frames ?? []).find((entry) => entry.topic === "workspace");
          if (workspace?.data?.stamp) {
            this.workspaceFrames.push({
              at: Date.now(),
              label,
              stamp: workspace.data.stamp,
              spaces: workspace.data.spaces ?? [],
              activeId: workspace.data.activeId,
            });
          }
        } catch {}
      });
    });
    await this.installRoutes(page, this.webMode);
    return page;
  }

  async stop() {
    try { await this.browser?.close(); } catch {}
    for (const child of [this.vite, ...this.children]) {
      if (!child?.pid) continue;
      try { process.kill(-child.pid, "SIGTERM"); } catch { try { child.kill("SIGTERM"); } catch {} }
    }
    await sleep(600);
    for (const child of [this.vite, ...this.children]) {
      if (!child?.pid) continue;
      try { process.kill(-child.pid, "SIGKILL"); } catch { try { child.kill("SIGKILL"); } catch {} }
    }
    if (!this.options.keep) fs.rmSync(this.root, { recursive: true, force: true });
    else note(`kept ${this.root}`);
  }
}

Object.assign(Run.prototype, panelMethods);
