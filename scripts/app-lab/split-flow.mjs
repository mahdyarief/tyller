import { sleep } from "./agents-tasks-helpers.mjs";
import { workerAction } from "./lab-common.mjs";
// agents-tasks.mjs --case split: a worker splits its task, one part splits again,
// the last level may not, and nothing stays open when the owner stops it.

const json = (text) => { try { return JSON.parse(text); } catch { return {}; } };

/** Opens the detail of a task in both windows. */
async function openTask(run, id) {
  for (const page of [run.wide, run.narrow]) {
    await run.openPanel(page);
    const card = run.panel(page).locator(`article[data-task-id="${id}"]`);
    const head = card.locator("button[aria-expanded]").filter({ has: page.locator("[data-task-title]") });
    if ((await head.getAttribute("aria-expanded")) !== "true") await head.click();
    await card.scrollIntoViewIfNeeded();
  }
}

/** The owner chooses the levels in the settings of the Coordinator. */
async function chooseLevels(run, check) {
  const { wide, narrow } = run;
  const levels = (page) => page.getByRole("button", { name: /^Sub-worker levels/ });
  for (const page of [wide, narrow]) {
    const panel = run.panel(page);
    if (await panel.isVisible()) await panel.getByRole("button", { name: "Close", exact: true }).click();
    const settings = page.getByRole("button", { name: "Chat settings" });
    if (!await settings.isVisible()) await page.getByRole("button", { name: /^Open Coordinator/ }).first().click();
    await settings.click();
    await levels(page).waitFor();
  }
  check("the setting starts with all levels", /3 levels/.test(await levels(wide).innerText()));
  await levels(narrow).click();
  await sleep(300);
  await run.shot("split-0-setting");
  await narrow.getByRole("option", { name: "2 levels", exact: true }).click();
  await sleep(500);
  const { subWorkerLevels } = await workerAction(wide, { kind: "list" });
  check("the owner sets the levels", subWorkerLevels === 2, JSON.stringify(subWorkerLevels));
  for (const page of [wide, narrow]) await page.keyboard.press("Escape");
}

export async function splitFlow(run, check) {
  const { wide } = run;
  await run.openPanel(wide);
  await run.startFixture(wide, "Codex");
  await workerAction(wide, { kind: "setApproval", mode: "always" });
  await chooseLevels(run, check);
  run.open("begin");
  const said = async (head, label, ms = 30_000) =>
    (await run.waitEvent(`${head}: ${label}`, (e) => e.event === "said" && e.head === head && e.label === label, ms)).text;
  const brief = async (head) => (await run.waitEvent(`brief of ${head}`, (e) => e.event === "brief" && e.head === head, 40_000)).text;

  const lead = await brief("lead first");
  check("the first worker reads that it may split", lead.includes("level 1 of 3") && lead.includes("=== HOW TO SPLIT ==="));
  const rows = json(await said("lead first", "start rows"));
  check("its part starts by itself", rows.status === "starting" && rows.part === true && rows.task === 2, JSON.stringify(rows));
  const part = await brief("rows");
  check("the part knows who gave it the work and its level", part.includes("The worker lead of the Space") && part.includes("own task #1") && part.includes("level 2 of 3"), part.slice(0, 500));
  const deep = await brief("deep");
  check("the last level reads that it cannot start workers", deep.includes("level 3 of 3, so you cannot start workers") && !deep.includes("HOW TO SPLIT"));
  const deeper = await said("deep", "start deeper");
  check("the last level is refused with what to do instead", /level_limit/.test(deeper) && /Do this part yourself/.test(deeper), deeper.slice(0, 300));
  const refused = await said("lead first", "refused");
  check("done is refused while a part is open, by name", /parts_open/.test(refused) && /#2 Part rows/.test(refused), refused.slice(0, 300));

  await workerAction(wide, { kind: "setApproval", mode: "ask" });
  run.open("ask");
  const asked = json(await said("lead first", "start header"));
  check("Ask first also holds for a part", asked.status === "pending_review" && asked.part === true && /decides/.test(asked.next ?? ""), JSON.stringify(asked).slice(0, 400));
  const approved = await run.approveIn(wide);
  check("the owner starts the part", approved.ok === true, JSON.stringify(approved));
  await brief("header");
  await said("header", "asked");
  await workerAction(wide, { kind: "setApproval", mode: "always" });
  run.open("fifth");
  const fifth = await said("lead first", "start fifth");
  check("parts count in the limit of the Space", /limit_reached/.test(fifth) && /Do this part yourself/.test(fifth), fifth.slice(0, 400));
  const foreign = await said("lead first", "foreign");
  check("a worker cannot name a task that is no part of its own", /not_your_part/.test(foreign), foreign.slice(0, 200));

  run.open("look");
  const { agents, tasks } = await run.waitEvent("the coordinator looks", (e) => e.event === "seen", 20_000);
  const row = (list, name) => list.find((r) => r.name === name);
  check("the coordinator sees who leads each part", row(agents, "rows")?.reportsTo === "lead" && row(agents, "deep")?.reportsTo === "rows" && !row(agents, "lead")?.reportsTo, JSON.stringify(agents).slice(0, 300));
  check("each part stands below its task", tasks.tasks.find((t) => t.id === 2)?.parentTask === 1 && tasks.tasks.find((t) => t.title === "Part deep")?.parentTask === 2);
  await said("lead first", "answered");
  await said("header", "done");
  await openTask(run, 1);
  await sleep(500);
  await run.shot("split-1-parts");
  for (const page of [run.wide, run.narrow]) await run.panel(page).getByRole("button", { name: "Board", exact: true }).click();
  await sleep(1500);
  await run.shot("split-1-board");
  for (const page of [run.wide, run.narrow]) await page.getByRole("dialog").getByRole("button", { name: /close/i }).first().click();

  run.open("deep");
  const early = await said("rows", "refused", 40_000);
  check("a part is refused too while its own part is open", /parts_open/.test(early), early.slice(0, 200));
  await said("rows", "done", 40_000);
  const inbox = await said("lead first", "inbox", 40_000);
  check("what the parts said is in the inbox of their worker", /Part #\d+ by worker header · question: Which columns/.test(inbox) && /worker rows · done: Result of rows/.test(inbox), inbox.slice(0, 600));
  run.open("close");
  const done = await said("lead first", "done", 40_000);
  check("done is taken once all parts are closed", /stay at the prompt/.test(done), done.slice(0, 300));
  const read = await run.waitEvent("the coordinator reads the result", (e) => e.event === "read", 20_000);
  const statuses = read.tasks.tasks.map((t) => `${t.id}:${t.status}`).sort();
  check("only the task itself is left to check", statuses.filter((s) => !s.endsWith(":done")).length === 1, statuses.join(" "));
  await openTask(run, 1);
  await sleep(500);
  await run.shot("split-2-done");

  run.open("again");
  await brief("lead second");
  const reused = json(await said("lead second", "reused"));
  check("a free worker is reused for a part", reused.name === "rows" && reused.sameTab === true, JSON.stringify(reused));
  await brief("rows stays");
  const list = await workerAction(wide, { kind: "list" });
  const running = list.runs.find((r) => r.tabName === "lead");
  await workerAction(wide, { kind: "stopRun", runId: running.runId, revision: running.revision });
  const after = await run.wait("the part stops with its task", 15_000, async () => {
    const now = await workerAction(wide, { kind: "list" });
    const again = now.tasks.find((t) => t.title === "Part again");
    return again?.status === "canceled" && !now.runs.some((r) => ["lead", "rows"].includes(r.tabName) && r.status === "running") ? now : null;
  });
  const open = after.tasks.filter((t) => !["done", "canceled"].includes(t.status));
  check("one task is left for the owner", open.length === 1 && open[0].id === 1, JSON.stringify(open.map((t) => [t.id, t.status, t.note])));
  await openTask(run, 1);
  await sleep(500);
  await run.shot("split-3-stopped");
  await wakeFlow(run, check, { said, brief });
  const errors = run.events().filter((e) => ["hook-failed", "error", "tool-error", "cli-failed"].includes(e.event));
  check("no stand-in had an error", errors.length === 0, JSON.stringify(errors.slice(0, 2)));
}

/** The worker of a split task ends its turn too early; later Tyller itself is restarted. */
async function wakeFlow(run, check, { said, brief }) {
  const { wide } = run;
  const woken = () => run.events().filter((e) => e.event === "woken");
  const task = async () => (await workerAction(wide, { kind: "list" })).tasks.find((t) => t.id === 1);
  run.open("wake");
  await brief("lead third");
  await said("lead third", "start solo");
  await brief("solo");
  await sleep(6_000);
  check("nothing is typed while its part works", woken().length === 0);
  run.open("solo");
  await said("solo", "done");
  const { text } = await run.waitEvent("the idle worker is woken", (e) => e.event === "woken", 30_000);
  check("it reads the report and that all parts are in", /by worker solo · done: Result of solo/.test(text) && /All parts are in/.test(text), text);
  const part = await run.wait("the part shows who checks it", 10_000, async () =>
    (await workerAction(wide, { kind: "list" })).tasks.find((t) => t.title === "Part solo" && t.reportsTo === "lead"));
  await openTask(run, part.id);
  await sleep(500);
  await run.shot("split-4-woken");
  // It stops again. The Coordinator in its terminal prints nothing for two minutes.
  const asks = await run.wait("the owner gets one question", 200_000, async () => {
    const now = await task();
    return now.status === "needs_you" && now.decision ? now : null;
  });
  check("the question says why nobody works on it", /Coordinator in its terminal does nothing/.test(asks.decision.question), asks.decision.question);
  check("one report is one message", woken().length === 1, String(woken().length));
  await openTask(run, 1);
  await sleep(500);
  await run.shot("split-5-asked");

  run.open("restart");
  const stopped = await run.waitEvent("the coordinator goes on with it", (e) => e.event === "answer" && e.label === "restart", 20_000);
  check("the idle worker goes on in its tab and conversation", stopped.status === "idle" && stopped.answer.sameTab === true && stopped.answer.conversation === "continues", JSON.stringify(stopped));
  await brief("lead fourth");
  await said("lead fourth", "start open");
  await brief("open");
  await wide.waitForTimeout(4_500); // the workspace file is saved 3 s after a change
  await run.stopApp();
  await run.startApp({ label: "app-restart" });
  for (const [name, page] of [["wide", wide], ["narrow", run.narrow]]) {
    await page.goto(`${run.base}/app/`);
    await run.waitAppReady(page, name);
  }
  await run.alignWindows(wide, run.narrow);
  await run.openPanel(wide);
  const list = await run.wait("the task asks after the restart", 20_000, async () => {
    const now = await workerAction(wide, { kind: "list" });
    return now.tasks.some((t) => t.status === "needs_you") ? now : null;
  });
  const asking = list.tasks.filter((t) => t.status === "needs_you");
  check("open parts leave one question after a restart", asking.length === 1 && asking[0].id === 1 && !!asking[0].decision, JSON.stringify(list.tasks.map((t) => [t.id, t.status, t.note])));
  await openTask(run, 1);
  await sleep(500);
  await run.shot("split-6-restarted");
}

/** --case split-real, with BRIEF_REAL_CLAUDE: one real program splits one small task in two. */
export async function splitRealFlow(run, check) {
  const { wide } = run;
  await run.openPanel(wide);
  await run.startFixture(wide, "Codex");
  await workerAction(wide, { kind: "setApproval", mode: "always" });
  run.open("begin");
  run.open("look");
  const trusted = new Set();
  const end = Date.now() + 240_000;
  let list;
  for (;;) {
    list = await workerAction(wide, { kind: "list" });
    // Each new program asks once whether to trust the folder of this run.
    for (const { tabName, status } of list.runs) {
      if (trusted.has(tabName) || status !== "running") continue;
      trusted.add(tabName);
      await sleep(6_000);
      await run.showWorker(wide, tabName);
      await wide.getByRole("tab", { name: new RegExp(tabName) }).filter({ visible: true }).first().click();
      await wide.mouse.click(700, 400);
      await sleep(500);
      await run.shot(`split-real-trust-${trusted.size}`);
      if (trusted.size === 1) { await wide.keyboard.press("ArrowDown"); await sleep(700); }
      await wide.keyboard.press("Enter");
      await sleep(4_000);
      // Then it may ask about files that the owner's own rules import: Enter says no.
      if (trusted.size === 1) await wide.keyboard.press("Enter");
      await sleep(2_000);
      await run.shot(`split-real-started-${trusted.size}`);
    }
    if (run.events().some((e) => e.event === "read") || Date.now() > end) break;
    await sleep(1_500);
  }
  const read = run.events().find((e) => e.event === "read");
  if (!read) {
    await run.showWorker(wide, "lead");
    await run.shot("split-real-late");
  }
  check("the real worker reported done", !!read);
  console.log(`report: ${read.run.report}`);
  const parts = read.tasks.tasks.filter((t) => t.parentTask === 1);
  console.log(`parts: ${JSON.stringify(parts.map((t) => [t.id, t.title, t.status, t.attempt?.name, t.attempt?.report]))}`);
  check("it split its task in two parts and closed both", parts.length === 2 && parts.every((t) => t.status === "done"));
  await openTask(run, 1);
  await sleep(500);
  await run.shot("split-real-done");
}
