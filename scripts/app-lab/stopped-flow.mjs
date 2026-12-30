import { workerAction } from "./lab-common.mjs";
// agents-tasks.mjs --case stopped: what a worker's tab shows after a stop by the
// coordinator, a stop by the person and an own end, each with and without a report.
// While a task is open only the person's stop after a report closes a tab. At the end
// three tasks are done: two tabs close by themselves after two quiet minutes, and one after a restart.

import { closePanel } from "./lab-common.mjs";
import { sleep } from "./agents-tasks-helpers.mjs";
const LINE = "[data-ended-terminal]";
const OLD = /pending or disconnected|has exited|disconnected/i;

export async function stoppedFlow(run, check) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  const tab = (page, name) => page.getByRole("tab", { name: new RegExp(name) });
  const look = async (name) => {
    for (const [, page] of pages) {
      await closePanel(run, page);
      // A page just loaded may not have its main tabs yet: look again, as the other flows do.
      await run.wait(`${name}: its tab is in a main tab`, 15_000, () => run.showWorker(page, name));
      await tab(page, name).first().click();
    }
  };
  const shows = async (name, text) => {
    for (const [width, page] of pages) {
      await run.wait(`${name}: ${width} says what happened`, 10_000, async () => {
        const line = page.locator(LINE).filter({ visible: true });
        const seen = (await line.innerText({ timeout: 1000 })).replace(/\s+/g, " ");
        if (text.test(seen) && /Open task/.test(seen) && /Close tab/.test(seen)) return true;
        throw new Error(seen);
      });
      const body = await page.locator("body").innerText();
      check(`${name}: ${width} says what happened, without the old sentence`, !OLD.test(body));
      check(`${name}: ${width} keeps the tab`, (await tab(page, name).count()) === 1);
    }
  };
  const gone = async (name) => {
    for (const [width, page] of pages) {
      await run.wait(`${name}: ${width} has no such tab`, 10_000, async () => (await tab(page, name).count()) === 0);
      const active = await page.locator('[role=tab][aria-selected=true]').count();
      check(`${name}: ${width} closed the tab and shows a neighbour`, active >= 1 && (await page.locator(LINE).filter({ visible: true }).count()) === 0);
    }
  };
  const ready = async (by) => {
    run.open(`spawn-${by}`);
    for (const kind of ["reported", "silent"])
      await run.waitEvent(`${by}-${kind} runs`, (e) => e.event === "ready" && e.label === `${by}-${kind}`, 40_000);
  };
  const rowOf = (page, title) => run.panel(page).locator("article[data-task-id]").filter({ hasText: title });
  const stopInPanel = async (page, name) => {
    await run.openPanel(page);
    await rowOf(page, name).getByRole("button", { name: `More: ${name}` }).click();
    await page.getByRole("menuitem", { name: /^Stop/ }).click();
    await run.panel(page).getByRole("button", { name: "Confirm stop", exact: true }).click();
  };

  const panel = await run.openPanel(wide);
  await run.startFixture(wide, "Codex");
  await workerAction(wide, { kind: "setApproval", mode: "always" });

  await ready("coordinator");
  await look("coordinator-reported");
  run.open("stop-reported");
  await shows("coordinator-reported", /Worker stopped by the coordinator at \d\d:\d\d/);
  await run.shot("stopped-1-coordinator-reported");
  await run.openPanel(wide);
  await run.openPanel(narrow);
  for (const [width, page] of pages) {
    const row = rowOf(page, "coordinator-reported");
    await run.wait(`${width}: the row names the coordinator's stop`, 10_000, async () => /Stopped by the coordinator/.test(await row.innerText()));
    check(`${width}: the row names the coordinator's stop`, true);
    await row.locator("button[aria-expanded]").filter({ has: page.locator("[data-task-title]") }).click();
    check(`${width}: the result stays in Tasks`, /Result of coordinator-reported/.test(await row.innerText()));
  }
  await run.shot("stopped-2-tasks");
  await look("coordinator-silent");
  run.open("stop-silent");
  await shows("coordinator-silent", /Worker stopped by the coordinator at \d\d:\d\d/);
  await run.shot("stopped-3-coordinator-silent");
  for (const [width, page] of pages) {
    await page.locator(LINE).filter({ visible: true }).getByRole("button", { name: "Open task" }).click();
    await run.wait(`${width}: Open task opens its row`, 8_000, async () =>
      (await rowOf(page, "coordinator-silent").locator('button[aria-expanded="true"]').count()) > 0);
    check(`${width}: Open task opens its row`, /Stopped by the coordinator/.test(await rowOf(page, "coordinator-silent").innerText()));
  }
  await run.shot("stopped-4-open-task");

  await ready("person");
  await look("person-reported");
  await stopInPanel(narrow, "person-reported");
  await gone("person-reported");
  await look("person-silent");
  await stopInPanel(wide, "person-silent");
  await look("person-silent");
  await shows("person-silent", /Worker stopped by you at \d\d:\d\d/);
  await run.shot("stopped-5-person-silent");

  await ready("itself");
  await look("itself-reported");
  run.open("exit-itself-reported");
  await shows("itself-reported", /Worker ended at \d\d:\d\d, after its report/);
  await run.shot("stopped-6-itself-reported");
  await look("itself-silent");
  run.open("exit-itself-silent");
  await shows("itself-silent", /Worker ended without a report at \d\d:\d\d/);
  await run.shot("stopped-7-itself-silent");
  // Nobody saw it end: a page opened later has the line and no screen.
  await wide.reload();
  await run.waitAppReady(wide, "wide");
  await look("itself-reported");
  await shows("itself-reported", /Worker ended at \d\d:\d\d, after its report/);
  await run.shot("stopped-8-opened-later");
  await wide.locator(LINE).filter({ visible: true }).getByRole("button", { name: "Close tab" }).click();
  await gone("itself-reported");

  await ready("done");
  await look("done-reported");
  const list = () => workerAction(wide, { kind: "list" });
  await run.wait("the last worker reported", 20_000, async () =>
    (await list()).runs.some((r) => r.title === "done-reported" && r.report));
  for (const name of ["coordinator-silent", "done-silent", "done-reported"]) {
    const task = (await list()).tasks.find((t) => t.title === name);
    await workerAction(wide, { kind: "setTaskStatus", task: task.id, revision: task.revision, status: "done" });
  }
  await sleep(20_000);
  for (const name of ["coordinator-silent", "done-silent", "done-reported"])
    for (const [width, page] of pages) {
      await run.showWorker(page, name);
      check(`${name}: ${width} keeps the tab at first`, (await tab(page, name).count()) === 1);
    }
  const closed = (name) => run.wait(`${name}: its tab closes with its task`, 150_000, async () => {
    const left = await Promise.all(pages.map(([, page]) => tab(page, name).count()));
    return left.every((count) => count === 0);
  });
  await Promise.all([closed("done-reported"), closed("coordinator-silent")]);
  for (const name of ["done-silent", "person-silent"])
    for (const [width, page] of pages) {
      await run.showWorker(page, name);
      check(`${name}: ${width} keeps the tab`, (await tab(page, name).count()) === 1);
    }
  const { runs, finished } = await list();
  check("the finished worker is gone and its result is not", !runs.some((r) => r.title === "done-reported")
    && finished.some((r) => r.title === "done-reported" && /Result of done-reported/.test(r.report)));
  await run.shot("stopped-9-tasks-done");

  // Tyller starts again before the two minutes are over.
  const own = (await list()).tasks.find((t) => t.title === "itself-silent");
  await workerAction(wide, { kind: "setTaskStatus", task: own.id, revision: own.revision, status: "done" });
  await sleep(4_500); // the workspace file is saved 3 s after a change
  await run.stopApp();
  await run.startApp({ label: "app-restart" });
  for (const [width, page] of pages) {
    await page.goto(`${run.base}/app/`);
    await run.waitAppReady(page, width);
  }
  await run.openPanel(wide);
  for (const [width, page] of pages) {
    await run.wait(`${width}: the tab is there after the restart`, 20_000, () => run.showWorker(page, "itself-silent"));
    check(`${width}: a restart keeps the tab at first`, (await tab(page, "itself-silent").count()) === 1);
  }
  await closed("itself-silent");
  for (const [width, page] of pages) {
    await run.showWorker(page, "person-silent");
    check(`person-silent: ${width} keeps the tab after the restart`, (await tab(page, "person-silent").count()) === 1);
  }
  await run.shot("stopped-10-restarted");
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
