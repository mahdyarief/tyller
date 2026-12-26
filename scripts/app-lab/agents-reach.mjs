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
import path from "node:path";
import { holdPort1420 } from "./dev-page.mjs";
import { Case } from "./agents-reach-case.mjs";
import { check, fail, note } from "./lab-common.mjs";
import { detectNewHost, parseArgs, sleep } from "./agents-reach-helpers.mjs";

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
