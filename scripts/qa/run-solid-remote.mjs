// Phase 4.3 browser-QA runner.
//
// Launches the isolated candidate release binary
// `tyller --remote-serve --bind loopback --port 18761` (under xvfb-run when
// present), with the env-gated QA pairing fixture, isolated XDG under
// .tools/profile/qa-run/, then runs the Playwright spec with one worker.
// Refuses occupied ports. Teardown is always a process-group SIGTERM, wait,
// then SIGKILL fallback, even on test failure, leaving 1520/1521/18761 free.
// `--preflight` only checks ports, versions, hashed-CSS in dist, and the
// candidate binary's presence (no browser, no listener).

import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { join, resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "../..");
const DEV_PORT = 1520;
const HMR_PORT = 1521;
const FIXTURE_PORT = 18761;
const QA_CODE = "AB39XK";
// Explicit authorized space admitted for the fixture device on its
// loopback pairing (TYLLER_QA_SPACE_IDS). Unset/empty would leave the
// device admitted nowhere and its stream fail-closed denied.
const QA_SPACE_IDS = process.env.TYLLER_QA_SPACE_IDS ?? "qa-fixture-space";
const PREFLIGHT = process.argv.includes("--preflight");
const BIN = join(ROOT, "src-tauri/target/solid2-phase4/release/tyller");

function fail(message) {
  console.error(`[qa-runner] ${message}`);
  process.exit(1);
}

function portFree(port) {
  return new Promise((res) => {
    const s = createServer();
    s.once("error", () => res(false));
    s.listen(port, "127.0.0.1", () => s.close(() => res(true)));
  });
}

async function assertPortsFree() {
  for (const [name, port] of [
    ["dev", DEV_PORT],
    ["hmr", HMR_PORT],
    ["fixture", FIXTURE_PORT],
  ]) {
    if (!(await portFree(port)))
      fail(`${name} port ${port} is occupied; refusing to start`);
  }
}

function sha256(file) {
  const h = createHash("sha256");
  h.update(readFileSync(file));
  return h.digest("hex");
}

function distChecks() {
  const html = join(ROOT, "dist/web-index.html");
  if (!existsSync(html)) fail("dist/web-index.html missing (run pnpm build first)");
  const text = readFileSync(html, "utf8");
  if (text.includes("/src/app/index.css"))
    fail("dist/web-index.html still references broken /src/app/index.css");
  const css = [...text.matchAll(/href="([^"]+\.css)"/g)].map((m) => m[1]);
  if (!css.length) fail("dist/web-index.html references no stylesheet asset");
  for (const href of css) {
    const rel = href.replace(/^\//, "");
    if (!existsSync(join(ROOT, "dist", rel))) fail(`hashed CSS missing: dist/${rel}`);
  }
  return css;
}

async function waitHttp(url, timeoutMs = 60000) {
  const deadline = Date.now() + timeoutMs;
  let lastErr;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(url, { redirect: "manual" });
      if (r.status < 500) return r;
    } catch (e) {
      lastErr = e;
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`timeout waiting for ${url}: ${lastErr?.message ?? "no response"}`);
}

const children = [];
function track(proc, name) {
  children.push({ proc, name });
  proc.on("exit", (code, signal) => {
    console.error(`[qa-runner] ${name} exited code=${code} signal=${signal}`);
  });
  return proc;
}

async function cleanup() {
  for (const { proc, name } of [...children].reverse()) {
    if (proc.exitCode === null) {
      groupsig(proc, "SIGTERM");
      const deadline = Date.now() + 5000;
      while (proc.exitCode === null && Date.now() < deadline)
        await new Promise((r) => setTimeout(r, 100));
      if (proc.exitCode === null) groupsig(proc, "SIGKILL");
      // Wait for actual exit after kill.
      const kd = Date.now() + 5000;
      while (proc.exitCode === null && Date.now() < kd)
        await new Promise((r) => setTimeout(r, 100));
      console.error(`[qa-runner] stopped ${name} pid=${proc.pid}`);
    }
  }
}

function groupsig(proc, sig) {
  try {
    process.kill(-proc.pid, sig); // negative pid = process group
  } catch {
    try {
      proc.kill(sig);
    } catch {}
  }
}

async function main() {
  await assertPortsFree();
  const css = distChecks();
  console.error(`[qa-runner] dist CSS ok: ${css.join(", ")}`);
  console.error(`[qa-runner] dist/web-index.html SHA-256 ${sha256(join(ROOT, "dist/web-index.html"))}`);

  if (PREFLIGHT) {
    if (!existsSync(BIN)) fail(`candidate binary missing: ${BIN} (run pnpm tauri build --no-bundle)`);
    console.error(`[qa-runner] preflight ok: ports free, hashed CSS present, binary present`);
    return;
  }

  if (!existsSync(BIN)) fail(`candidate binary missing: ${BIN} (run pnpm tauri build --no-bundle)`);

  const profileBase = process.env.QA_PROFILE
    ? resolve(ROOT, process.env.QA_PROFILE)
    : join(ROOT, ".tools/profile/qa-run");
  for (const sub of ["data", "config", "cache", "state"]) mkdirSync(join(profileBase, sub), { recursive: true });
  const env = {
    ...process.env,
    XDG_DATA_HOME: join(profileBase, "data"),
    XDG_CONFIG_HOME: join(profileBase, "config"),
    XDG_CACHE_HOME: join(profileBase, "cache"),
    XDG_STATE_HOME: join(profileBase, "state"),
    PATH: `${join(ROOT, ".tools/bin")}:${process.env.PATH ?? ""}`,
    TYLLER_QA_PAIRING_CODE: QA_CODE,
    TYLLER_QA_SPACE_IDS: QA_SPACE_IDS,
  };
  console.error(`[qa-runner] isolated profile: ${profileBase}`);

  const baseUrl = `http://127.0.0.1:${FIXTURE_PORT}`;

  const hasXvfb = existsSync("/usr/bin/xvfb-run") || existsSync("/usr/bin/Xvfb");
  const [cmd, args] = hasXvfb
    ? ["xvfb-run", ["-a", BIN, "--remote-serve", "--bind", "loopback", "--port", String(FIXTURE_PORT)]]
    : [BIN, ["--remote-serve", "--bind", "loopback", "--port", String(FIXTURE_PORT)]];
  const fixture = track(
    spawn(cmd, args, { cwd: ROOT, env, stdio: "inherit", detached: true }),
    "tyller-remote-serve",
  );

  const cleanupAndExit = async (code) => {
    await cleanup();
    for (const [name, port] of [
      ["dev", DEV_PORT],
      ["hmr", HMR_PORT],
      ["fixture", FIXTURE_PORT],
    ]) {
      if (!(await portFree(port)))
        console.error(`[qa-runner] WARN ${name} port ${port} still busy after cleanup`);
    }
    process.exit(code);
  };
  process.on("SIGINT", () => void cleanupAndExit(130));
  process.on("SIGTERM", () => void cleanupAndExit(143));

  // Readiness: real /monitor HTML, /api/me 401 denial, hashed CSS MIME.
  const monitor = await waitHttp(`${baseUrl}/monitor`);
  if (monitor.status !== 200) fail(`GET /monitor expected 200, got ${monitor.status}`);
  const monitorBody = await monitor.text();
  if (!monitorBody.includes("<!doctype") && !monitorBody.includes("<html")) {
    fail("GET /monitor did not return HTML");
  }
  // SPA asset reference check against the live listener.
  const cssHref = [...monitorBody.matchAll(/href="([^"]+\.css)"/g)].map((m) => m[1])[0];
  if (!cssHref) fail("live /monitor references no stylesheet");
  const cssRes = await fetch(`${baseUrl}${cssHref.startsWith("/") ? cssHref : "/" + cssHref}`);
  const mime = cssRes.headers.get("content-type") ?? "";
  if (cssRes.status !== 200 || !mime.includes("text/css"))
    fail(`live CSS ${cssHref} expected 200 text/css, got ${cssRes.status} ${mime}`);
  console.error(`[qa-runner] live CSS ok: ${cssHref} (${mime})`);
  const me = await fetch(`${baseUrl}/api/me`);
  if (me.status !== 401) fail(`GET /api/me expected 401 denial, got ${me.status}`);
  console.error(`[qa-runner] /api/me denial ok (401)`);

  const pw = spawn(
    "pnpm",
    [
      "exec",
      "playwright",
      "test",
      "scripts/qa/solid-remote.spec.ts",
      "--workers=1",
      "--retries=0",
      "--reporter=line",
    ],
    {
      cwd: ROOT,
      env: {
        ...env,
        QA_BASE_URL: baseUrl,
        QA_PAIRING_CODE: QA_CODE,
        QA_PROFILE_DIR: profileBase,
      },
      stdio: "inherit",
      detached: true,
    },
  );
  const code = await new Promise((res) => pw.on("exit", (c) => res(c ?? 1)));
  await cleanupAndExit(code);
}

main().catch(async (e) => {
  console.error(e);
  await cleanup();
  process.exit(1);
});
