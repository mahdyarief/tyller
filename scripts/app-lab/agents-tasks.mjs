#!/usr/bin/env node
// S6 of the agent tasks plan (#518): the task list end to end, with the
// stand-in agents (scenario "tasks"), a desktop host and two /app windows, one
// 1440 wide and one 390 with touch, on the same Space.
//
//   node scripts/app-lab/agents-tasks.mjs --binary PATH [--web DIR] [--cli PATH]
//        [--base PATH] [--out DIR] [--keep] [--case freebuff|monitor|names|stopped|reuse|approval|approval-cli|approval-space|small|install|groups|groups-walk|groups-walk-phone]
//
// --case freebuff runs only the Freebuff worker: the person copies and pastes.
// --case monitor watches a Freebuff worker and one typed by hand: running,
// quiet and ended, without a byte from Tyller.
// --case reuse gives several tasks to the same workers: one tab, one session.
// --case approval proposes a worker and looks for the question everywhere; approval-cli
// does it with a coordinator that has only the CLI, approval-space with the coordinator
// in a Space a web page made. All over plain HTTP.
// --case small loses an approval request in a restart, deletes a Space with tabs and
// opens a tab in place of a closed one.
// --case install presses Install for missing agents; its npm is a stand-in.
// --case groups starts four workers: one main tab per agent. --case groups-walk (and
// groups-walk-phone) is one sitting of a person, from a Space with old tabs to a reload.
// --case names starts a custom agent by its short name; nobody sees its id.
//
// The host runs as a headless test service on its own free port with a
// temporary HOME and XDG folders; ports 7681 and 8681 are never used and no
// real agent is started. The installed base binary gets a copy of the data
// folder, never the installed folder.

import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { chromium } from "playwright";
import { holdPort1420 } from "./dev-page.mjs";
import { reuseFlow } from "./reuse-flow.mjs";
import { stoppedFlow } from "./stopped-flow.mjs";
import { approvalFlow } from "./approval-flow.mjs";
import { installFlow, prepareInstall } from "./install-flow.mjs";
import { groupsFlow } from "./groups-flow.mjs";
import { prepareWalk, walkFlow } from "./groups-walk.mjs";
import { smallFlow } from "./small-flow.mjs";

const HERE = import.meta.dirname;
const REPO = path.resolve(HERE, "../..");
const FAKES = path.join(REPO, "src-tauri/tests/fakes");
const TMP = process.env.REACH_TMP || path.join(os.homedir(), "tmp");
// The build under test and the installed release may have different app
// identifiers, so different folder names; the copy is renamed for each of them.
const BASE_ID = "io.github.mahdyarief.tyller";
// Browsers trust 127.0.0.1 like HTTPS. Under this name /app is what a person
// gets over plain HTTP: a page without navigator.clipboard.
const PLAIN_HOST = "tyller.test";
const PAIR_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CUSTOM_ID = "custom-5a3i2f3v2v0p";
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

function parseArgs(argv) {
  const options = {
    binary: path.join(REPO, "../target-agent-resume/debug/tyller"),
    web: path.join(REPO, "web"),
    cli: null,
    base: "",
    out: path.join(TMP, "agent-tasks-e2e"),
    keep: false,
    port: null,
    case: "tasks",
  };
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
    else if (arg === "--base" || arg.startsWith("--base=")) options.base = value("--base");
    else if (arg === "--out" || arg.startsWith("--out=")) options.out = value("--out");
    else if (arg === "--keep") options.keep = true;
    else if (arg === "--case" || arg.startsWith("--case=")) options.case = value("--case");
    else if (arg === "--port" || arg.startsWith("--port=")) options.port = Number(value("--port"));
    else if (arg === "--help" || arg === "-h") {
      console.log("usage: agents-tasks.mjs --binary PATH [--web DIR] [--cli PATH] [--base PATH] [--out DIR]");
      process.exit(0);
    } else fail(`unknown option ${arg}`);
  }
  options.binary = path.resolve(options.binary);
  if (!fs.existsSync(options.binary)) fail(`binary not found: ${options.binary}`);
  if (options.web) options.web = path.resolve(options.web);
  if (!options.cli) {
    const sibling = path.join(path.dirname(options.binary), "tyller-cli");
    if (fs.existsSync(sibling)) options.cli = sibling;
  }
  if (options.cli) options.cli = path.resolve(options.cli);
  if (!options.cli || !fs.existsSync(options.cli)) fail("tyller-cli not found next to the binary; pass --cli PATH");
  // Without --base: the release build beside the tested debug build.
  options.base = path.resolve(options.base || path.join(path.dirname(options.binary), "../release/tyller"));
  options.out = path.resolve(options.out);
  return options;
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
  } catch {
    return true;
  }
}

async function waitPortFree(port, ms = 20_000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await portFree(port)) return true;
    await sleep(300);
  }
  return false;
}

class Run {
  constructor(options) {
    this.options = options;
    this.root = path.join(TMP, `agents-tasks-${process.pid}`);
    this.home = path.join(this.root, "home");
    this.logDir = path.join(this.home, "fake-agents");
    this.eventsFile = path.join(this.logDir, "events.jsonl");
    this.children = [];
    this.pageErrors = [];
    this.workspaceFrames = [];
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

  /** Lets the stand-in coordinator go on (see gate() in fake-agent.mjs). */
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
    if (this.options.case === "install") prepareInstall(this, fakebin);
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
    const end = Date.now() + 60_000;
    for (;;) {
      const text = await page.locator("body").innerText().catch(() => "");
      if (text.includes("Agents") && !text.includes("No Spaces assigned") && !text.includes("Loading Tyller")) return;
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

  panel(page) {
    return page.getByRole("complementary", { name: "Agents", exact: true });
  }

  async openPanel(page) {
    const panel = this.panel(page);
    if (await panel.isVisible().catch(() => false)) return panel;
    await page.locator("button[title=Agents][aria-expanded]").first().click();
    await panel.waitFor({ timeout: 8000 });
    return panel;
  }

  /** Chooses in a dropdown of the panel; its list opens outside the panel. */
  async choose(page, label, option) {
    await this.panel(page).getByLabel(label).click();
    await page.getByRole("option", { name: option, exact: true }).click();
  }

  async status(page, id) {
    const row = this.panel(page).locator(`article[data-task-id="${id}"]`);
    if (!(await row.count())) return null;
    const button = row.locator('button[aria-label^="Status:"]');
    if (await button.count()) {
      // A row that moves to another group is gone for a moment: the caller reads again.
      const label = await button.first().getAttribute("aria-label", { timeout: 1000 }).catch(() => null);
      if (label === null) return null;
      const match = /^Status: ([^.]+)\./.exec(label ?? "");
      return match ? match[1] : label;
    }
    return null;
  }

  async noteText(page, id) {
    const row = this.panel(page).locator(`article[data-task-id="${id}"]`);
    if (!(await row.count())) return null;
    const note = row.locator("[data-task-note]");
    return (await note.count()) ? (await note.first().innerText()).trim() : "";
  }

  async groupLabel(page, id) {
    return await this.panel(page).evaluate((root, taskId) => {
      const row = root.querySelector(`article[data-task-id="${taskId}"]`);
      if (!row) return null;
      let label = null;
      for (const child of row.parentElement.children) {
        if (child === row) break;
        if (child.tagName === "H3") label = child.querySelector("span")?.textContent?.trim() ?? child.textContent.trim();
      }
      return label;
    }, id);
  }

  async openClosed(page) {
    const panel = this.panel(page);
    const header = panel.locator("h3", { hasText: "Closed" });
    if (!(await header.count())) return;
    const show = header.getByRole("button", { name: "Show", exact: true });
    if (await show.count() && await show.isVisible().catch(() => false)) await show.click();
  }

  /** Shows the main tab that holds a worker's sub tab; false when none does. */
  async showWorker(page, name) {
    const sub = page.getByRole("tablist", { name: "Workspace tabs" }).getByRole("tab", { name: new RegExp(name) }).filter({ visible: true });
    if (await sub.count()) return true;
    for (const main of await page.getByRole("tablist", { name: "Main tabs" }).getByRole("tab").filter({ visible: true }).all()) {
      await main.click();
      if (await sub.first().waitFor({ timeout: 700 }).then(() => true, () => false)) return true;
    }
    return false;
  }

  /** Opens the reported file of a task from another tab and expects its text. */
  async openFile(page, id, step) {
    const row = this.panel(page).locator(`article[data-task-id="${id}"]`);
    const head = row.locator("button[aria-expanded]").filter({ has: page.locator("[data-task-title]") });
    if ((await head.getAttribute("aria-expanded")) !== "true") await head.click();
    const text = page.locator(".cm-content", { hasText: "CSV rows: 3" }).filter({ visible: true });
    // The file opens beside the shell, in the same main tab: go to the shell in its row.
    await page.getByRole("tablist", { name: "Main tabs" }).getByRole("tab", { name: "home" }).click();
    await page.getByRole("tablist", { name: "Workspace tabs" }).getByRole("tab", { name: "home" }).filter({ visible: true }).first().click();
    await text.waitFor({ state: "hidden", timeout: 5000 });
    await row.getByRole("button", { name: "Open file", exact: true }).click();
    await text.waitFor({ timeout: 8000 });
    check(`${step}: Open file shows the reported file`, true);
    await head.click();
  }

  async agentCount(page) {
    const text = await page.locator("button[title=Agents][aria-expanded]").first().textContent().catch(() => "");
    const match = /(\d+)\s+waiting\s+decisions?/.exec(text ?? "");
    return match ? Number(match[1]) : 0;
  }

  /** Fails when something covers the bar's button: a person must reach it. */
  async reachable(page, name, step) {
    const button = page.getByRole("region", { name: "Approval", exact: true })
      .getByRole("button", { name, exact: true });
    const what = `${step}: ${name} is not covered`;
    await this.wait(what, 5_000, async () => {
      const hit = await button.evaluate((el) => {
        const box = el.getBoundingClientRect();
        const top = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
        return { ok: !!top && el.contains(top), top: top?.closest("[aria-label]")?.getAttribute("aria-label") ?? top?.tagName };
      }, undefined, { timeout: 1000 });
      if (!hit.ok) throw new Error(`covered by ${hit.top}`);
      return true;
    });
    check(what, true);
  }

  /** A real click, with the panel left open. */
  async approveIn(page) {
    const bar = page.getByRole("region", { name: "Approval", exact: true });
    await bar.getByRole("button", { name: "Approve 1", exact: true }).click();
    const outcome = await this.wait("approving the worker", 10_000, async () => {
      const alert = bar.getByRole("alert");
      if (await alert.count() && await alert.first().isVisible().catch(() => false)) {
        return { error: (await alert.first().innerText()).trim() };
      }
      if (!(await bar.isVisible().catch(() => false))) return { ok: true };
      const text = (await bar.innerText().catch(() => "")).replace(/\s+/g, " ");
      if (!/wants \d+ (worker|workers)/.test(text)) return { ok: true };
      return null;
    });
    return outcome;
  }

  async shot(step, { wide, narrow } = this) {
    fs.mkdirSync(this.options.out, { recursive: true });
    await wide.screenshot({ path: path.join(this.options.out, `wide-${step}.png`) });
    await narrow.screenshot({ path: path.join(this.options.out, `narrow-${step}.png`) });
    note(`pictures for step ${step} in ${this.options.out}`);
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

async function flow(run) {
  const { wide, narrow } = run;
  const widePanel = await run.openPanel(wide);
  const narrowPanel = await run.openPanel(narrow);

  // Step 1: the coordinator starts by the button and writes two tasks.
  await run.choose(wide, "Coordinator agent", "Codex");
  await widePanel.getByRole("button", { name: "Start", exact: true }).click();
  await run.wait("step 1: two task_create calls", 30_000, async () => {
    const all = run.events().filter((e) => e.event === "created");
    return all.length >= 2 ? all[1] : null;
  });
  const second = run.events().filter((e) => e.event === "created")[1];
  const createdAt = second.at;
  let step1State = "";
  const shown = await run.wait("step 1: both windows show two Planned tasks", 2_000, async () => {
    const [a, b] = await Promise.all([run.status(wide, 1), run.status(narrow, 1)]);
    const [c, d] = await Promise.all([run.status(wide, 2), run.status(narrow, 2)]);
    step1State = `wide:1=${a},2=${c} narrow:1=${b},2=${d}`;
    return a === "Planned" && b === "Planned" && c === "Planned" && d === "Planned" ? { a } : null;
  }).catch(async (error) => {
    fail(`${error.message} (${step1State}; wide: ${firstLine(await run.panel(wide).innerText().catch(() => ""))} | narrow: ${firstLine(await run.panel(narrow).innerText().catch(() => ""))})`);
  });
  const elapsed = Date.now() - createdAt;
  check("step 1: both windows showed both tasks in Planned within 2 s, no reload", elapsed <= 2000, `${elapsed} ms`);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    check(`step 1: ${name} has the Planned group`, (await run.panel(page).locator("h3", { hasText: "Planned" }).count()) > 0);
  }

  // Step 6: plain text and refused characters.
  const refused = await run.wait("step 6: direction characters are refused", 15_000, async () => {
    const list = run.events().filter((e) => e.event === "refused");
    return list.length >= 3 ? list : null;
  });
  check("step 6: three direction-character writes were refused", refused.length === 3, refused.map((e) => e.tool).join(","));
  check("step 6: nothing with a direction character was accepted", !run.events().some((e) => e.event === "refused-missed"));
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    const row = run.panel(page).locator('article[data-task-id="1"]');
    const title = await row.locator("[data-task-title]").innerText();
    const note = await row.locator("[data-task-note]").innerText();
    check(`step 6: ${name} shows the tag title as plain text`, title === "Fix <b>CSV</b> import", title);
    check(`step 6: ${name} shows the link note as plain text`, note === "See https://example.test/csv and <b>bold</b>", note.slice(0, 80));
    const injected = await row.locator("b, a, script").count();
    check(`step 6: ${name} built no HTML or link from task text`, injected === 0, `${injected} injected elements`);
  }

  // Step 2: one proposal makes the task Needs you; count 1; approve in the
  // narrow window.
  await run.wait("step 2: Needs you in both windows", 30_000, async () => {
    const [a, b] = await Promise.all([run.status(wide, 1), run.status(narrow, 1)]);
    return a === "Needs you" && b === "Needs you";
  });
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    const count = await run.agentCount(page);
    check(`step 2: ${name} Agents count is 1`, count === 1, String(count));
    const bar = page.getByRole("region", { name: "Approval", exact: true });
    // The bar reads its own list, so it may follow the row by a moment.
    await run.wait(`step 2: ${name} approval bar asks`, 5_000, () => bar.isVisible());
    check(`step 2: ${name} approval bar asks`, true);
    await run.reachable(page, "Approve 1", `step 2: ${name}`);
    const text = (await bar.innerText().catch(() => "")).replace(/\s+/g, " ");
    check(`step 2: ${name} bar names the one worker`, text.includes("wants 1 worker"), text.slice(0, 120));
    const note = await run.noteText(page, 1);
    check(`step 2: ${name} leaves the task Needs you`, (await run.groupLabel(page, 1)) === "Needs you" && /approve/i.test(note ?? ""), `${await run.groupLabel(page, 1)} ${note}`);
  }
  await run.shot("step2");

  const approval = await run.approveIn(narrow);
  if (approval.error) {
    const wire = (run.wireErrors ?? []).at(-1);
    fail(`step 2: the approval was refused: ${approval.error}${wire ? ` (host reply ${wire.code}: ${wire.message})` : ""}`);
  }
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 2: ${name} shows In progress after approval`, 10_000, async () =>
      (await run.status(page, 1)) === "In progress");
    check(`step 2: ${name} shows In progress after approval`, (await run.status(page, 1)) === "In progress");
    check(`step 2: ${name} Agents count is 0 after approval`, (await run.agentCount(page)) === 0, String(await run.agentCount(page)));
  }

  run.open("question");

  // Step 3: the worker asks a question; it is answered in the inbox (the
  // ordinary way), the worker goes on and reports done; the coordinator
  // checks it and completes the task.
  await run.wait("step 3: the question shows as Needs you in both windows", 30_000, async () => {
    const [a, b] = await Promise.all([run.status(wide, 1), run.status(narrow, 1)]);
    if (a !== "Needs you" || b !== "Needs you") return null;
    const text = await run.panel(wide).innerText();
    return text.includes("Which delimiter should the CSV import use?") ? true : null;
  });
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    const text = (await run.panel(page).innerText()).replace(/\s+/g, " ");
    check(`step 3: ${name} shows the question text`, text.includes("Which delimiter should the CSV import use?"));
  }
  // The question's bar must be in reach too, with the panel open.
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) await run.reachable(page, "Open tab", `step 3: ${name}`);
  await run.shot("step3");
  await narrow.getByRole("region", { name: "Approval", exact: true }).getByRole("button", { name: "Open tab", exact: true }).click();
  await narrowPanel.waitFor({ state: "hidden", timeout: 5000 });
  await run.reachable(narrow, "Open tab", "step 3: narrow, panel closed");
  check("step 3: narrow Open tab uncovers the worker's terminal", true);
  await run.openPanel(narrow);
  run.open("answer");
  await run.waitEvent("step 3: the answer reached the worker inbox", (e) => e.event === "answered" && e.role === "worker", 20_000);
  await run.waitEvent("step 3: the worker reported done", (e) => e.event === "reported" && e.state === "done", 30_000);
  await run.wait("step 3: task 1 is Waiting in both windows", 20_000, async () => {
    const [a, b] = await Promise.all([run.status(wide, 1), run.status(narrow, 1)]);
    if (a !== "Waiting" || b !== "Waiting") return null;
    const [c, d] = await Promise.all([run.noteText(wide, 1), run.noteText(narrow, 1)]);
    return c === "Reported, coordinator checks it" && d === "Reported, coordinator checks it" ? true : null;
  });
  check("step 3: both windows showed Waiting, reported, coordinator checks it", true);
  await run.openFile(wide, 1, "step 3: running worker");
  run.open("complete");
  await run.waitEvent("step 3: the coordinator completed the task", (e) => e.event === "completed", 20_000);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 3: ${name} shows task 1 Done in the closed group`, 10_000, async () => {
      await run.openClosed(page);
      return (await run.status(page, 1)) === "Done" && (await run.groupLabel(page, 1)) === "Closed";
    });
    check(`step 3: ${name} has task 1 in the closed group`, (await run.status(page, 1)) === "Done");
  }

  // Step 4: a person cancels task 2 in the wide window by keyboard only; the
  // coordinator's wait returns with it and its old-revision update gets
  // task_closed.
  const row2 = widePanel.locator('article[data-task-id="2"]');
  await row2.locator('button[aria-label^="Status:"]').focus();
  await wide.keyboard.press("Enter");
  await wide.getByRole("menu").waitFor({ timeout: 5000 });
  await wide.keyboard.press("End");
  await wide.keyboard.press("Enter");
  await run.waitEvent("step 4: the coordinator's wait woke on the canceled task", (e) => e.event === "update-after-cancel", 40_000);
  const refusedUpdate = run.events().find((e) => e.event === "update-after-cancel");
  check("step 4: updating a canceled task is refused with task_closed", refusedUpdate.ok === false && /task_closed/.test(refusedUpdate.reason ?? ""), JSON.stringify(refusedUpdate));
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 4: ${name} shows task 2 Canceled in the closed group`, 10_000, async () => {
      await run.openClosed(page);
      return (await run.status(page, 2)) === "Canceled" && (await run.groupLabel(page, 2)) === "Closed";
    });
  }

  // Step 5: a second worker runs; its task is canceled by the person. The
  // question comes first with focus on Back; after Cancel and stop the
  // worker's terminal ends and the task is Canceled.
  const proposed2 = await run.waitEvent("step 5: the coordinator proposed the second worker", (e) =>
    e.event === "proposed" && e.name === "frontend", 40_000);
  note(`step 5: proposed ${proposed2.name}`);
  await run.reachable(narrow, "Approve 1", "step 5: narrow");
  const approval2 = await run.approveIn(narrow);
  if (approval2.error) fail(`step 5: the approval of the second worker was refused: ${approval2.error}`);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 5: ${name} shows task 3 In progress`, 10_000, async () =>
      (await run.status(page, 3)) === "In progress");
  }
  await run.waitEvent("step 5: the second worker is running", (e) => e.event === "reported" && e.state === "progress" && /front end/i.test(e.task ?? ""), 20_000);
  const row3 = narrowPanel.locator('article[data-task-id="3"]');
  await row3.locator('button[aria-label^="Status:"]').focus();
  await narrow.keyboard.press("Enter");
  await narrow.getByRole("menu").waitFor({ timeout: 5000 });
  await narrow.keyboard.press("End");
  await narrow.keyboard.press("Enter");
  const confirm = await run.wait("step 5: the cancel question with focus on Back", 8000, async () => {
    const group = row3.getByRole("group", { name: "Confirm cancel task" });
    if (!(await group.isVisible().catch(() => false))) return null;
    const text = (await group.innerText()).replace(/\s+/g, " ");
    if (!/Cancel this task and stop frontend\? Unsaved work may be lost\./.test(text)) return { wrong: text };
    if (!(await narrow.evaluate(() => document.activeElement?.hasAttribute("data-back")))) return { wrong: "focus not on Back" };
    return { ok: true, text };
  });
  if (confirm.wrong) fail(`step 5: the question was wrong: ${confirm.wrong}`);
  await run.shot("step5");
  await narrow.keyboard.press("Shift+Tab");
  await narrow.keyboard.press("Enter");
  await run.wait("step 5: task 3 is Canceled in both windows", 15_000, async () => {
    for (const page of [wide, narrow]) {
      await run.openClosed(page);
      if ((await run.status(page, 3)) !== "Canceled") return null;
      if ((await run.groupLabel(page, 3)) !== "Closed") return null;
    }
    return true;
  });
  const pidText = fs.existsSync(path.join(run.logDir, "frontend.pid")) ? fs.readFileSync(path.join(run.logDir, "frontend.pid"), "utf8").trim() : "";
  const pid = Number(pidText);
  check("step 5: the second worker's pid was recorded", Number.isInteger(pid) && pid > 0, pidText);
  await run.wait("step 5: the second worker's terminal ended", 15_000, async () => {
    try { process.kill(pid, 0); return false; } catch { return true; }
  });

  // Step 7: the coordinator sets a task In progress, then the service
  // restarts on the same data.
  const ready = await run.waitEvent("step 7: the coordinator set a task In progress", (e) =>
    e.event === "ready-for-restart" && e.ok === true, 40_000);
  note(`step 7: task ${ready.task} In progress before restart`);
  await run.wait("step 7: both windows show task 4 In progress", 10_000, async () =>
    (await run.status(wide, 4)) === "In progress" && (await run.status(narrow, 4)) === "In progress");
  await run.stopApp();
  await run.startApp({ label: "app-restart" });
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.reload(page);
    await run.waitAppReady(page, name);
  }
  await run.alignWindows(wide, narrow);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.openPanel(page);
  }
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 7: ${name} shows the tasks after restart`, 15_000, async () => {
      await run.openClosed(page);
      const statuses = await Promise.all([1, 2, 3, 4].map((id) => run.status(page, id)));
      return statuses[0] === "Done" && statuses[1] === "Canceled" && statuses[2] === "Canceled" && statuses[3] === "Waiting";
    });
    check(`step 7: ${name} shows task 4 Waiting after restart`, (await run.groupLabel(page, 4)) === "Waiting",
      await run.groupLabel(page, 4));
    const note7 = await run.noteText(page, 4);
    check(`step 7: ${name} says "Tyller restarted, result unknown"`, note7 === "Tyller restarted, result unknown", note7);
  }

  await run.openFile(wide, 1, "step 7: ended worker after the restart");

  // Step 9, for each host's pages before they close: no New task button.
  const noNewTask = async (pages) => {
    for (const [name, page] of Object.entries(pages)) {
      const panel = await run.openPanel(page);
      const text = await panel.innerText();
      check(`step 9: no New task button in ${name}`, !/New task/i.test(text) && (await panel.getByRole("button", { name: /New task/i }).count()) === 0);
    }
  };
  await noNewTask({ wide, narrow });
  await Promise.all([wide.close(), narrow.close()]);

  // Step 8: the installed base version reads a copy of the same data; its run
  // history is complete; going back to the new build finds the tasks again.
  await run.stopApp(); // copy data at rest, not while the host writes it
  const copyRoot = path.join(TMP, `agents-tasks-${process.pid}-copy`);
  fs.rmSync(copyRoot, { recursive: true, force: true });
  fs.mkdirSync(copyRoot, { recursive: true });
  fs.cpSync(path.join(run.root, "xdg"), path.join(copyRoot, "xdg"), { recursive: true });
  fs.cpSync(run.home, path.join(copyRoot, "home"), { recursive: true });
  const copyEnv = {
    ...run.env,
    HOME: path.join(copyRoot, "home"),
    XDG_CONFIG_HOME: path.join(copyRoot, "xdg", "config"),
    XDG_DATA_HOME: path.join(copyRoot, "xdg", "data"),
    XDG_CACHE_HOME: path.join(copyRoot, "xdg", "cache"),
    XDG_STATE_HOME: path.join(copyRoot, "xdg", "state"),
    XDG_RUNTIME_DIR: path.join(copyRoot, "xdg", "run"),
  };
  // Asked from the folders the build under test has made, not assumed.
  const testedIds = new Set(["config", "data"].flatMap((dir) =>
    fs.readdirSync(path.join(copyRoot, "xdg", dir)).filter((name) => /^io\.github\.mahdyarief\.tyller(\.|$)/.test(name))));
  if (testedIds.size !== 1) throw new Error(`expected one app folder of the tested build, found: ${[...testedIds].join(", ") || "none"}`);
  const [testedId] = testedIds;
  const renameCopy = (from, to) => {
    if (from === to) return;
    for (const dir of ["config", "data", "cache", "state"]) {
      const source = path.join(copyRoot, "xdg", dir, from);
      if (!fs.existsSync(source)) continue;
      fs.rmSync(path.join(copyRoot, "xdg", dir, to), { recursive: true, force: true });
      fs.renameSync(source, path.join(copyRoot, "xdg", dir, to));
    }
  };
  renameCopy(testedId, BASE_ID);
  await run.startApp({ binary: run.options.base, web: false, env: copyEnv, root: copyRoot, label: "base" });
  const basePages = {};
  run.shown = basePages;
  for (const [name, context] of Object.entries(run.contexts)) {
    const page = await run.newPage(context, `${name}-base`);
    await page.goto(`${run.base}/app/`);
    await run.waitAppReady(page, `${name} base`);
    basePages[name] = page;
  }
  await run.alignWindows(basePages.wide, basePages.narrow, "wide-base", "narrow-base");
  for (const [name, page] of Object.entries(basePages)) {
    const panel = await run.openPanel(page);
    await run.wait(`step 8: the base version shows the complete run history in ${name}`, 15_000, async () => {
      await run.openClosed(page);
      const text = await panel.innerText();
      if (text.includes("backend") && text.includes("frontend")) return true;
      throw new Error(`panel says ${text.replace(/\s+/g, " ").slice(0, 200)}`);
    });
    check(`step 8: the base version shows both runs, backend and frontend, in ${name}`, true);
  }
  await run.shot("step8-base", basePages);
  await Promise.all(Object.values(basePages).map((page) => page.close()));
  await run.stopApp();
  renameCopy(BASE_ID, testedId);
  await run.startApp({ binary: run.options.binary, web: true, env: copyEnv, root: copyRoot, label: "new-on-copy" });
  const newPages = {};
  run.shown = newPages;
  for (const [name, context] of Object.entries(run.contexts)) {
    const page = await run.newPage(context, `${name}-new-copy`);
    await page.goto(`${run.base}/app/`);
    await run.waitAppReady(page, `${name} new copy`);
    await run.openPanel(page);
    newPages[name] = page;
  }
  await run.alignWindows(newPages.wide, newPages.narrow, "wide-new-copy", "narrow-new-copy");
  for (const [name, page] of Object.entries(newPages)) {
    await run.openPanel(page);
    await run.wait(`step 8: going back to the new build finds the tasks in ${name}`, 15_000, async () => {
      await run.openClosed(page);
      const statuses = await Promise.all([1, 2, 3, 4].map((id) => run.status(page, id)));
      if (statuses.join() === "Done,Canceled,Canceled,Waiting") return true;
      throw new Error(`tasks 1 to 4 show ${statuses.join()}; panel says ${(await run.panel(page).innerText()).replace(/\s+/g, " ").slice(0, 200)}`);
    });
    check(`step 8: back on the new build ${name} shows tasks 1 to 4 as before`, true);
  }
  await noNewTask(newPages);

  // Step 9: no page error, no token in any log.
  check("step 9: no page errors in either window", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
  const logs = [];
  for (const file of fs.readdirSync(run.root).filter((name) => name.endsWith(".log"))) {
    logs.push(...fs.readFileSync(path.join(run.root, file), "utf8").split("\n").filter((line) => !/pair=|Pair the first device|pairing code/i.test(line)));
  }
  if (fs.existsSync(run.eventsFile)) logs.push(...fs.readFileSync(run.eventsFile, "utf8").split("\n"));
  const leaked = logs.filter((line) => line.includes(run.code) || /\b(?:token|cookie)\s*[=:]\s*[A-Za-z0-9_-]{16,}/i.test(line) || /\b[0-9a-f]{40,}\b/i.test(line));
  check("step 9: no token in any log", leaked.length === 0, leaked.slice(0, 2).join(" | ").slice(0, 200));
}

async function freebuffFlow(run) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  for (const [name, page] of pages) {
    check(`${name}: plain HTTP, no navigator.clipboard`, await page.evaluate(() => !isSecureContext && navigator.clipboard === undefined));
  }
  const both = (what, id, want) => run.wait(what, 20_000, async () => {
    const seen = await Promise.all(pages.map(([, page]) => run.status(page, id)));
    if (seen.every((status) => status === want)) return true;
    throw new Error(`task ${id} shows ${seen.join(" and ")}`);
  }).then(() => check(what, true));
  const freebuff = (name) => run.events().filter((e) => e.agent === "freebuff" && e.event === name);

  await run.openPanel(narrow);
  await run.openPanel(wide);
  await run.choose(wide, "Coordinator agent", "Codex");
  await run.panel(wide).getByRole("button", { name: "Start", exact: true }).click();

  // The first task by the wide window, the follow-up by the narrow one.
  for (const [index, [label, page, tab]] of [["first", wide, "helper"], ["second", narrow, "helper"]].entries()) {
    const id = index + 1;
    const proposed = await run.waitEvent(`${label}: proposed`, (e) => e.event === "proposed" && e.label === label, 40_000);
    check(`${label}: the coordinator hears that a person approves`, /^Nothing has run yet\. A person must approve it: tell them once to press Approve/.test(proposed.next ?? ""), proposed.next);
    const bar = page.getByRole("region", { name: "Approval", exact: true });
    await run.wait(`${label}: the bar asks`, 10_000, () => bar.isVisible());
    await run.wait(`${label}: the bar shows freebuff-auth run auto`, 10_000, async () => {
      const text = await bar.innerText();
      if (text.includes("freebuff-auth run auto")) return true;
      const details = bar.getByRole("button", { name: /Review|Details|Show/ }).first();
      if (await details.count()) await details.click();
      throw new Error(text.replace(/\s+/g, " ").slice(0, 200));
    });
    check(`${label}: the bar shows freebuff-auth run auto`, true);
    await run.shot(`freebuff-${id}a-approve`);
    const approval = await run.approveIn(page);
    if (approval.error) fail(`${label}: approval refused: ${approval.error}`);
    // The second task goes to the same Freebuff, which nobody starts again.
    await run.wait(`${label}: the stand-in runs`, 15_000, async () => freebuff("started").length === 1);
    check(`${label}: started as run auto`, freebuff("started").at(-1).argv.join(" ") === "run auto");
    await both(`${label}: Needs you in both windows`, id, "Needs you");
    await run.openPanel(page);
    const row = run.panel(page).locator(`article[data-task-id="${id}"]`);
    const note = await run.noteText(page, id);
    check(`${label}: says where to paste`, note === `Copy the task, then ${page === narrow ? "paste it and press Enter" : "press Ctrl+V and Enter"} in "${tab}".`, note);
    const copy = row.getByRole("button", { name: "Copy & open tab", exact: true });
    check(`${label}: one main button`, (await copy.count()) === 1);
    for (const other of ["Copy", "Open tab", "I pasted it", "Stop worker", "Take over"]) {
      check(`${label}: no ${other} beside it`, (await row.getByRole("button", { name: other, exact: true }).count()) === 0);
    }
    const shown = await row.locator("pre").textContent();
    const told = await run.waitEvent(`${label}: the coordinator hears that a person pastes`, (e) =>
      e.event === "wait-return" && e.label === label && e.status === "waiting_paste", 20_000);
    check(`${label}: next says so once and to keep waiting`, (told.next ?? "").split("pastes it").length === 2 && /do not end your turn/.test(told.next), told.next);
    // Long enough for a wrong automatic paste to show up.
    await sleep(4000);
    const before = freebuff("input").length;
    check(`${label}: nothing was typed into Freebuff`, before === 0 || (index === 1 && before === run.inputsBefore), String(before));
    await run.shot(`freebuff-${id}b-copy`);
    await copy.click();
    if (page === narrow) await run.panel(page).waitFor({ state: "hidden", timeout: 5000 });
    await run.wait(`${label}: the keyboard is in the terminal`, 5000, () =>
      page.evaluate(() => document.activeElement?.getAttribute("aria-label") === "Terminal input"));
    await sleep(1500); // the tab's terminal takes its size; a wrong paste shows up
    check(`${label}: the button itself sent no byte`, freebuff("input").length === before);
    await run.shot(`freebuff-${id}b2-opened`);
    // An Enter for Freebuff's own start screen, then the paste, then its Enter.
    const still = async (why) => {
      const seen = freebuff("input").length;
      await sleep(1500);
      check(`${label}: ${why} keeps the card`, seen === freebuff("input").length && (await run.status(narrow === page ? wide : page, id)) === "Needs you");
      return seen;
    };
    await page.keyboard.press("Enter");
    await run.wait(`${label}: the lone Enter arrived`, 8000, async () => freebuff("input").length > before);
    const entered = await still("an Enter without the task");
    await page.keyboard.press("Control+V");
    await run.wait(`${label}: the paste arrived`, 8000, async () => freebuff("input").length > entered);
    await still("a paste without Enter");
    await page.keyboard.press("Enter");
    const task = await run.wait(`${label}: the task arrived`, 8000, async () => freebuff("task")[index]);
    const plain = (text) => text.replace(/\r\n?/g, "\n").trim();
    check(`${label}: the whole task arrived`, plain(task.text) === plain(shown), `${task.text.length} characters`);
    check(`${label}: the text names the exact tyller-cli`, /^"\/.*tyller-cli"$/.test(task.program ?? ""), task.program);
    await run.openPanel(page);
    await both(`${label}: In progress after Enter, without another click`, id, "In progress");
    check(`${label}: before the worker's first call`, !freebuff("ran").some((e) => e.at >= task.at));
    const menu = async (name) => {
      await row.getByRole("button", { name: /^More:/ }).click();
      await page.getByRole("menuitem", { name: "Open tab", exact: true }).waitFor({ timeout: 5000 });
      const items = (await page.getByRole("menuitem").allInnerTexts()).map((item) => item.trim());
      check(`${label}: ${name}`, items.includes("Copy & open tab") && !items.includes("Message"), items.join(", "));
      await run.shot(`freebuff-${id}c-working`);
      await page.keyboard.press("Escape");
    };
    await menu("the menu still copies the task and has no message");
    const noForm = async (when) => {
      for (const [name, other] of pages) {
        await run.openPanel(other);
        check(`${label}: no message field ${when} in ${name}`, (await run.panel(other).getByRole("textbox").count()) === 0);
      }
    };
    await noForm("while it works");
    run.open(`call-${label}`);
    await run.wait(`${label}: its first call worked`, 8000, async () => freebuff("ran").some((e) => e.at >= task.at && e.ok));
    if (id === 1) {
      run.open(`ask-${label}`);
      await both(`${label}: its question needs the person`, id, "Needs you");
      await noForm("for its question");
      const text = (await row.innerText()).replace(/\s+/g, " ");
      check(`${label}: the row shows the question and Open tab once`, text.includes("Question: Which icon do you mean?") && (await row.getByRole("button", { name: "Open tab", exact: true }).count()) === 1, text);
      await run.shot(`freebuff-${id}c2-asks`);
      await row.getByRole("button", { name: "Open tab", exact: true }).click();
      await run.wait(`${label}: the keyboard is in the terminal again`, 5000, () =>
        page.evaluate(() => document.activeElement?.getAttribute("aria-label") === "Terminal input"));
      await page.keyboard.type("the blue one");
      await page.keyboard.press("Enter");
      await run.wait(`${label}: the answer arrived`, 8000, async () => freebuff("answered").length === 1);
    }
    run.open(`report-${label}`);
    await both(`${label}: Waiting after the report`, id, "Waiting");
    run.open(`complete-${label}`);
    await run.waitEvent(`${label}: completed`, (e) => e.event === "completed" && e.label === label, 20_000);
    for (const [name, other] of pages) {
      await run.wait(`${label}: Done in ${name}`, 10_000, async () => {
        await run.openClosed(other);
        return (await run.status(other, id)) === "Done";
      });
    }
    check(`${label}: Done in both windows`, true);
    await run.shot(`freebuff-${id}d-done`);
    run.inputsBefore = freebuff("input").length;
  }
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}

async function monitorFlow(run) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  const mode = (name) => fs.writeFileSync(path.join(run.home, "reach-fake/freebuff-mode"), `${name}\n`);
  const freebuff = (name) => run.events().filter((e) => e.agent === "freebuff" && e.event === name);
  const list = (page) => page.getByRole("region", { name: "Workspace agents", exact: true });
  const openList = async (page) => {
    if (await list(page).isVisible().catch(() => false)) return;
    const view = page.locator("button[aria-label=Agents][aria-pressed]").filter({ visible: true });
    if (!(await view.count())) await page.getByRole("button", { name: "Toggle sidebar", exact: true }).first().click();
    await view.first().click();
    await list(page).waitFor({ timeout: 8000 });
  };
  const closeList = async (page) => {
    if (page === narrow && await list(page).isVisible().catch(() => false)) {
      await page.getByRole("button", { name: "Toggle sidebar", exact: true }).first().click();
    }
  };
  /** Both terminals show `want` in both windows. */
  const shows = async (what, want, ms) => {
    for (const [name, page] of pages) {
      await openList(page);
      await run.wait(`${what} in ${name}`, ms, async () => {
        const rows = await list(page).locator('button[data-agent-row][aria-label*="Freebuff"]').evaluateAll((found) => found.map((row) => row.getAttribute("aria-label")));
        if (rows.length === 2 && rows.every((row) => want.test(row))) return true;
        throw new Error(JSON.stringify(rows));
      });
      check(`${what} in ${name}`, true);
    }
  };

  mode("spin");
  // By hand: the person types the command into the shell of the first tab.
  await wide.getByRole("tab", { name: "home" }).first().click();
  await run.wait("the keyboard is in the shell", 8000, async () => {
    await wide.mouse.click(700, 400);
    await sleep(500);
    return wide.evaluate(() => document.activeElement?.getAttribute("aria-label") === "Terminal input");
  });
  await wide.keyboard.type("~/fakebin/freebuff-auth run auto", { delay: 20 });
  await wide.keyboard.press("Enter");
  await run.wait("the hand-opened stand-in started", 15_000, async () => freebuff("started").length === 1);

  await run.openPanel(wide);
  await run.choose(wide, "Coordinator agent", "Codex");
  await run.panel(wide).getByRole("button", { name: "Start", exact: true }).click();
  await run.waitEvent("the worker was proposed", (e) => e.event === "proposed" && e.label === "monitor", 40_000);
  const bar = wide.getByRole("region", { name: "Approval", exact: true });
  await run.wait("the bar asks", 10_000, () => bar.isVisible());
  const approval = await run.approveIn(wide);
  if (approval.error) fail(`approval refused: ${approval.error}`);
  await run.wait("the worker started", 15_000, async () => freebuff("started").length === 2);
  // Without a paste, so every byte the stand-ins get would be from Tyller: an
  // older page's "I pasted it" ends the wait.
  await run.wait("an older page says that it is pasted", 10_000, async () => {
    const frame = run.workspaceFrames.findLast((entry) => entry.label === "wide");
    const space = frame.spaces.find((entry) => entry.id === "default");
    const scope = { spaceId: "default", activationEpoch: space.orchestration.activationEpoch, bootId: frame.stamp.bootId };
    return wide.evaluate(async (scope) => {
      const call = (action) => globalThis.__TAURI_INTERNALS__.invoke("orchestration_workers", { request: { ...scope, action } });
      const run = (await call({ kind: "list" })).runs.find((entry) => entry.status === "waiting_paste");
      await call({ kind: "dismissBrief", runId: run.runId, revision: run.revision });
      return true;
    }, scope);
  });
  await run.wait("the task is In progress", 10_000, async () => (await run.status(wide, 1)) === "In progress");

  await shows("both are recognised and running", /running/, 15_000);
  await run.shot("monitor-1-running");
  const look = async (label) => {
    run.open(`look-${label}`);
    return run.waitEvent(`the coordinator looked: ${label}`, (e) => e.event === "look" && e.label === label, 40_000);
  };
  const agentsIn = (seen) => (Array.isArray(seen.terminals) ? seen.terminals : seen.terminals.terminals ?? [])
    .filter((terminal) => terminal.agent?.name === "freebuff");
  const running = await look("running");
  check("list_terminals names both", agentsIn(running).length === 2 && agentsIn(running).every((t) =>
    t.agent.state === "running" && Math.abs(running.at - t.lastOutputAt) < 5000), JSON.stringify(running.terminals));
  check("agent_list and agent_status tell the last output", [running.agents[0], running.status].every((r) =>
    r.quiet === undefined && Math.abs(running.at - r.lastOutputAt) < 5000), JSON.stringify(running.status));

  mode("still");
  const stopped = await run.wait("the stand-ins stopped printing", 5000, async () =>
    freebuff("mode").filter((e) => e.mode === "still").length === 2 && Date.now());
  await shows("still running at first", /running/, 1000);
  await shows("both are quiet", /quiet since/, 75_000);
  const after = Math.round((Date.now() - stopped) / 1000);
  check("quiet came after a minute, not earlier", after >= 55, `${after} s`);
  await run.shot("monitor-2-quiet");
  check("silence does not change the task", (await run.openPanel(wide)) && (await run.status(wide, 1)) === "In progress");
  const quiet = await look("quiet");
  check("list_terminals says quiet", agentsIn(quiet).length === 2 && agentsIn(quiet).every((t) => t.agent.state === "quiet"), JSON.stringify(quiet.terminals));
  check("agent_list says quiet and keeps the status", quiet.agents[0].quiet === true && quiet.agents[0].status === running.agents[0].status);
  check("no answer has screen contents", !/Working|stand-in/.test(JSON.stringify([running, quiet])));

  mode("redraw");
  await sleep(4000);
  await shows("one redraw stays quiet", /quiet since/, 1000);
  mode("spin");
  await shows("steady output is running again", /running/, 10_000);

  for (const [, page] of pages) await closeList(page);
  mode("end");
  await run.openPanel(wide);
  await run.wait("the task needs the person", 15_000, async () => (await run.status(wide, 1)) === "Needs you");
  const why = await run.noteText(wide, 1);
  check("the reason is plain", /^Freebuff ended without a report\./.test(why), why);
  const gone = await run.waitEvent("agent_wait returned", (e) => e.event === "wait-return" && e.agents?.some((a) => a.status === "gone"), 20_000);
  check("agent_wait woke for the end and carries the task", gone.tasks.some((t) => t.id === 1 && t.status === "needs_you"), JSON.stringify(gone.tasks));
  const wakes = run.events().filter((e) => e.event === "wait-return" && e.changed === true);
  check("nothing else woke it", wakes.length === 1, String(wakes.length));
  const ended = await run.waitEvent("the coordinator looked: ended", (e) => e.event === "look" && e.label === "ended", 10_000);
  check("no terminal has the agent any more", agentsIn(ended).length === 0 && ended.agents.workers?.length === 0 && /^You have no worker/.test(ended.agents.next), JSON.stringify(ended.terminals));
  await run.openPanel(narrow);
  await run.wait("the narrow window shows it too", 10_000, async () => (await run.status(narrow, 1)) === "Needs you");
  await run.shot("monitor-3-ended");
  for (const [name, page] of pages) {
    await openList(page);
    await run.wait(`the list has no Freebuff in ${name}`, 5000, async () =>
      (await list(page).locator('button[data-agent-row][aria-label*="Freebuff"]').count()) === 0);
  }
  // /app has no history of ends; its count on the Agents button tells it.
  for (const [name, page] of pages) check(`${name}: one decision waits, told once`, (await run.agentCount(page)) === 1);
  check("the stand-ins received no byte", freebuff("input").length === 0, String(freebuff("input").length));
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}

async function namesFlow(run) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  const noId = async (when) => {
    for (const [name, page] of pages) {
      const found = await page.evaluate(() => [...document.querySelectorAll("*")].flatMap((e) =>
        [e.getAttribute("aria-label"), e.getAttribute("title"), ...(e.matches("script, style") ? [] :
          [...e.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data))])
        .filter((text) => text?.includes("custom-")));
      check(`${when}: no id in ${name}`, found.length === 0, found.slice(0, 2).join(" | "));
    }
  };
  const panel = await run.openPanel(wide);
  await panel.getByLabel("Coordinator agent").click();
  await wide.getByRole("option", { name: "Codex", exact: true }).waitFor();
  const agents = (await wide.getByRole("option").allInnerTexts()).map((text) => text.trim());
  check("the coordinator list has the label", agents.includes("Command Code"), agents.join(", "));
  await wide.getByRole("option", { name: "Codex", exact: true }).click();
  await noId("before the start");
  await run.shot("names-1-start");
  await panel.getByRole("button", { name: "Start", exact: true }).click();
  const asked = await run.waitEvent("the worker was proposed", (e) => e.event === "proposed" && e.label === "names", 40_000);
  check("the start text has the short name", asked.names.at(-1) === "command-code", asked.names.join(", "));
  check("an unknown name is answered with the names", /unknown_agent/.test(asked.wrong) && asked.wrong.includes(asked.names.join(", ")), asked.wrong);
  check("the short name is accepted", asked.ok, asked.reason ?? "");
  await run.openPanel(narrow);
  for (const [name, page] of pages) {
    const bar = page.getByRole("region", { name: "Approval", exact: true });
    await run.wait(`${name}: the bar shows the label`, 10_000, async () => (await bar.innerText()).includes("Command Code"));
    check(`${name}: the bar shows the label`, true);
  }
  await noId("while it asks");
  await run.shot("names-2-approval");
  const approval = await run.approveIn(wide);
  if (approval.error) fail(`approval refused: ${approval.error}`);
  await run.waitEvent("the custom agent started and reported", (e) => e.event === "reported" && e.role === "worker", 30_000);
  run.open("look");
  const seen = await run.waitEvent("the coordinator looked", (e) => e.event === "look" && e.label === "names");
  check("agent_list and agent_status have the short name", seen.agents?.[0]?.provider === "command-code" && seen.status?.provider === "command-code", JSON.stringify(seen.status));
  check("nothing the coordinator read has an id", !JSON.stringify([asked, seen]).includes("custom-"));
  for (const [name, page] of pages) {
    await run.wait(`${name}: the task shows the label`, 10_000, async () => (await run.panel(page).innerText()).includes("Command Code"));
    check(`${name}: the task shows the label`, true);
  }
  await noId("while it runs");
  await run.shot("names-3-running");
  for (const [name, page] of pages) {
    const list = page.getByRole("region", { name: "Workspace agents", exact: true });
    const view = page.locator("button[aria-label=Agents][aria-pressed]").filter({ visible: true });
    if (!(await view.count())) await page.getByRole("button", { name: "Toggle sidebar", exact: true }).first().click();
    await view.first().click();
    const row = list.locator('button[data-child="true"]');
    await run.wait(`${name}: the sidebar row shows the label`, 10_000, async () => {
      const text = await row.getAttribute("aria-label");
      if (text.includes("Command Code")) return true;
      throw new Error(text);
    });
    const text = (await list.innerText()).replace(/\s+/g, " ");
    check(`${name}: the sidebar shows the label and no unknown state`, !/unknown|→/.test(text), text);
  }
  await noId("in the sidebar");
  await run.shot("names-4-sidebar");
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}

const options = parseArgs(process.argv.slice(2));
const run = new Run(options);
console.log(`agents-tasks: binary ${options.binary}`);
console.log(`agents-tasks: cli ${options.cli}`);
console.log(`agents-tasks: web ${options.web}; base ${options.base}`);
try {
  run.prepare();
  await run.startVite();
  await run.startApp();
  if (["freebuff", "approval", "approval-cli", "approval-space"].includes(options.case)) run.base = run.base.replace("127.0.0.1", PLAIN_HOST);
  await run.openWindows();
  await ({ freebuff: freebuffFlow, monitor: monitorFlow, names: namesFlow, stopped: stoppedFlow, reuse: reuseFlow, groups: groupsFlow, "groups-walk": walkFlow, "groups-walk-phone": (...all) => walkFlow(...all, { phone: true }), approval: approvalFlow, install: installFlow, small: smallFlow, "approval-cli": (...all) => approvalFlow(...all, { cli: true }), "approval-space": (...all) => approvalFlow(...all, { own: true }) }[options.case] ?? flow)(run, check);
  console.log("ALL PASS");
} catch (error) {
  console.log(`FAIL case tasks: ${error.message}`);
  try {
    if (run.wide) await run.shot("failure", run.shown ?? run);
  } catch {}
  if (run.pageErrors?.length) console.log(`note page errors: ${run.pageErrors.slice(0, 2).join(" | ")}`);
  if (run.appLog) {
    try {
      const tail = fs.readFileSync(run.appLog, "utf8").split("\n")
        .filter((line) => line && !/pair=|PAIRING|pairing code/i.test(line)).slice(-4).join(" | ");
      if (tail) note(`host log: ${tail.slice(0, 400)}`);
    } catch {}
  }
  process.exitCode = 1;
} finally {
  await run.stop();
  if (!options.keep) try { fs.rmSync(path.join(TMP, `agents-tasks-${process.pid}-copy`), { recursive: true, force: true }); } catch {}
}
