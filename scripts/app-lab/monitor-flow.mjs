import fs from "node:fs";
import path from "node:path";
import { check, fail } from "./lab-common.mjs";
import { sleep } from "./agents-tasks-helpers.mjs";

export async function monitorFlow(run) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  const mode = (name) => fs.writeFileSync(path.join(run.home, "reach-fake/freebuff-mode"), `${name}\n`);
  const freebuff = (name) => run.events().filter((e) => e.agent === "freebuff" && e.event === name);
  const list = (page) => page.getByRole("region", { name: "Terminal agents", exact: true });
  const openList = async (page) => {
    if (await list(page).isVisible().catch(() => false)) return;
    const view = page.locator("button[aria-label=Terminals][aria-pressed]").filter({ visible: true });
    if (!(await view.count())) await page.getByRole("button", { name: "Toggle sidebar", exact: true }).first().click();
    await view.first().click();
    await list(page).waitFor({ timeout: 8000 });
  };
  const closeList = async (page) => {
    if (page === narrow && await list(page).isVisible().catch(() => false)) {
      await page.getByRole("button", { name: "Toggle sidebar", exact: true }).first().click();
    }
  };
  /** Worker task status takes precedence over terminal activity (613a3f80). */
  const shows = async (what, want, ms) => {
    for (const [name, page] of pages) {
      await openList(page);
      await run.wait(`${what} in ${name}`, ms, async () => {
        const rows = await list(page).locator('button[data-agent-row][aria-label*="Freebuff"]').evaluateAll((found) => found.map((row) => row.getAttribute("aria-label")));
        if (rows.length === 2 && rows.some(row => row.startsWith("Fix the icon,") && row.endsWith("in progress")) && rows.some(row => !row.startsWith("Fix the icon,") && want.test(row))) return true;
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
  await run.startFixture(wide, "Codex");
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
  await shows("the manual terminal is quiet and the worker keeps its task status", /quiet since/, 75_000);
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
