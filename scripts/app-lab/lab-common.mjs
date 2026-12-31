import { execFileSync } from "node:child_process";
import path from "node:path";
import fs from "node:fs";
import net from "node:net";
import { randomBytes } from "node:crypto";

const PAIR_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

export function fail(message) {
  console.log(`FAIL ${message}`);
  process.exitCode = 1;
  throw new Error(message);
}
export function check(name, ok, detail = "") {
  console.log(`${ok ? "ok" : "FAIL"} ${name}${detail ? ` — ${detail}` : ""}`);
  if (!ok) {
    process.exitCode = 1;
    throw new Error(`${name}: ${detail}`);
  }
}
export function note(text) {
  console.log(`note ${text}`);
}
export function randomCode() {
  let out = "";
  for (const byte of randomBytes(6)) out += PAIR_ALPHABET[byte % PAIR_ALPHABET.length];
  return out;
}
export function readJsonLines(file) {
  if (!fs.existsSync(file)) return [];
  const lines = fs.readFileSync(file, "utf8").split("\n").filter(Boolean);
  const out = [];
  for (const line of lines) {
    try { out.push(JSON.parse(line)); } catch {}
  }
  return out;
}
export function firstLine(text) {
  return String(text ?? "").split("\n").map((line) => line.trim()).find(Boolean)?.slice(0, 220) ?? "";
}
export async function freePort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}
export async function portFree(port) {
  try {
    await fetch(`http://127.0.0.1:${port}/`, { signal: AbortSignal.timeout(500) });
    return false;
  } catch {
    return true;
  }
}
/** The first paired device can enable orchestration in Settings for its active Space. */
export async function enableAgents(page, space = "Default") {
  const button = page.getByRole("button", { name: /^Open Coordinator/ }).first();
  if (await button.isVisible()) return;
  await page.evaluate(() => (location.hash = "#settings/orchestration"));
  const toggle = page.getByRole("switch", { name: `Agent Orchestration for ${space}`, exact: true });
  await toggle.waitFor();
  if (!(await toggle.isChecked())) await toggle.click();
  await page.waitForFunction(() => document.querySelector('[role="switch"][aria-checked="true"]'));
  await page.evaluate(() => (location.hash = ""));
  await button.waitFor();
}

export async function closePanel(run, page) {
  const panel = run.panel(page);
  if (await panel.isVisible().catch(() => false)) await panel.getByRole("button", { name: "Close", exact: true }).click();
}

// The 1.2 chat no longer offers a terminal coordinator form. For the worker
// scenarios only, start the existing stand-in through the same host action.
// Scope it to the worker list actually requested by this test page.
const scopes = new WeakMap();
export function watchWorkerScope(page) {
  function record(body) {
    if (!body) return;
    let call;
    try { call = JSON.parse(body); } catch { return; }
    if (call.cmd !== "orchestration_workers") return;
    const { spaceId, activationEpoch, bootId } = call.args.request;
    scopes.set(page, { spaceId, activationEpoch, bootId });
  }
  page.on("request", r => {
    if (r.url().endsWith("/api/app/invoke")) record(r.postData());
  });
  page.on("websocket", ws => ws.on("framesent", ({ payload }) => {
    if (!String(payload).startsWith("{")) return;
    const frame = JSON.parse(String(payload));
    if (frame.path === "/api/app/invoke" && frame.body) record(Buffer.from(frame.body, "base64"));
  }));
}

/** The Space and activation that the page last asked about. */
export const workerScope = (page) => scopes.get(page);

export async function openTasks(page) {
  const tasks = page.getByRole("complementary", { name: "Tasks", exact: true });
  if (!await tasks.isVisible()) {
    await page.getByRole("button", { name: /^Open Coordinator/ }).first().click();
    await page.getByRole("region", { name: "Space chat" }).getByRole("button", { name: "Tasks", exact: true }).click();
    await tasks.waitFor();
  }
  return tasks;
}

export async function startFixture(page, agent = "Codex") {
  const provider = agent.toLowerCase();
  // Workers start without asking by default. The scenarios walk through the question.
  await workerAction(page, { kind: "setApproval", mode: "ask" });
  return workerAction(page, { kind: "startCoordinator", command: provider, provider, requestId: crypto.randomUUID() });
}

export async function workerAction(page, action) {
  const scope = scopes.get(page);
  if (!scope) throw new Error("Missing worker scope after opening Tasks");
  return page.evaluate(request => window.__TAURI_INTERNALS__.invoke("orchestration_workers", { request }), { ...scope, action });
}

// Keep worktrees outside the fixture repository, even when the Space is HOME.
export function seedWorkerProject(home) {
  const project = path.join(home, "project");
  fs.mkdirSync(project);
  const git = (...args) => execFileSync("git", ["-C", project, ...args], {
    env: { PATH: "/usr/bin:/bin", HOME: home, GIT_CONFIG_NOSYSTEM: "1" },
  });
  git("init", "-q", "-b", "main");
  git("-c", "user.name=QA", "-c", "user.email=qa@invalid", "commit", "--allow-empty", "-qm", "base");
  return project;
}
