// agents-tasks.mjs --case reuse (#547): new work goes to a free worker first.
// opencode and claude stand-ins get several tasks; the person sees one tab per
// worker, clicks in one, and later types in it.

export async function reuseFlow(run, check) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  const tabs = (page) => page.getByRole("tablist", { name: /^(Main|Workspace) tabs$/ }).getByRole("tab").evaluateAll((all) => all.map((tab) => tab.textContent.trim()));
  const count = async (page, name) => (await tabs(page)).filter((tab) => tab.includes(name)).length;
  const answer = async (label) => (await run.waitEvent(`answer ${label}`, (e) => e.event === "answer" && e.label === label, 40_000)).answer;
  const task = (head) => run.waitEvent(`${head} runs`, (e) => e.event === "task" && e.head === head, 40_000);
  const finish = async (head) => {
    const slug = head.replaceAll(" ", "-");
    run.open(`report-${slug}`);
    run.open(`complete-${slug}`);
    return run.waitEvent(`${head} is complete`, (e) => e.event === "completed" && e.label === head, 40_000);
  };
  const closePanel = async (page) => {
    const panel = run.panel(page);
    if (await panel.isVisible().catch(() => false)) await panel.getByRole("button", { name: "Close", exact: true }).click();
  };
  const list = (page) => page.getByRole("region", { name: "Workspace agents", exact: true });
  const toggle = (page) => page.getByRole("button", { name: "Toggle sidebar", exact: true }).first().click();
  const openList = async (page) => {
    if (await list(page).isVisible().catch(() => false)) return;
    const view = page.locator("button[aria-label=Agents][aria-pressed]").filter({ visible: true });
    if (!(await view.count())) await toggle(page);
    await view.first().click();
    await list(page).waitFor({ timeout: 8000 });
  };
  /** One row per worker in the Agents list: its present task and state. */
  const rows = async (what, want) => {
    for (const [name, page] of pages) {
      await closePanel(page);
      await openList(page);
      await run.wait(`${what} in ${name}`, 15_000, async () => {
        const seen = await list(page).locator('button[data-child="true"]').evaluateAll((all) => all.map((row) => row.getAttribute("aria-label")));
        if (seen.length === want.length && want.every(([tab, state]) => seen.some((row) => row.startsWith(`${tab},`) && row.toLowerCase().includes(state)))) return true;
        throw new Error(JSON.stringify(seen));
      });
      check(`${what} in ${name}`, true);
    }
  };
  const closeList = async () => { if (await list(narrow).isVisible().catch(() => false)) await toggle(narrow); };
  const type = async (page, name, act) => {
    await closeList();
    await run.showWorker(page, name);
    await page.getByRole("tab", { name: new RegExp(`^${name}|${name}`) }).first().click();
    await run.wait(`the keyboard is in ${name}`, 8000, async () => {
      await page.mouse.click(700, 400);
      await new Promise((done) => setTimeout(done, 400));
      return page.evaluate(() => document.activeElement?.getAttribute("aria-label") === "Terminal input");
    });
    await act();
  };

  const panel = await run.openPanel(wide);
  await run.choose(wide, "Coordinator agent", "Codex");
  await panel.getByRole("button", { name: "Start", exact: true }).click();
  await run.choose(wide, "Worker approval", "Always allow");
  await panel.getByText("Workers start without asking").waitFor();
  run.open("begin");

  const one = await task("oc one");
  check("task 1 starts a worker", (await answer("oc-1")).status === "starting");
  const before = await run.wait("the tab of task 1", 10_000, async () => {
    await run.showWorker(wide, "builder");
    const seen = await tabs(wide);
    return seen.some((tab) => tab.includes("builder")) ? seen : null;
  });
  const done = await finish("oc one");
  check("a complete worker is free for the coordinator", done.run.free === true && done.run.complete === true, JSON.stringify(done.run));
  const refused = await answer("oc-refused");
  check("a second spawn starts nothing and names the free worker", refused.status === "worker_free" && refused.name === "builder" && /agent_assign/.test(refused.advice), refused.advice);

  const two = await task("oc two");
  const follow = await answer("oc-2");
  check("the next task goes on in the same tab and conversation", follow.name === "builder" && follow.sameTab === true && follow.conversation === "continues", JSON.stringify(follow));
  check("opencode resumed the same session after the old process ended", two.resumed && two.session === one.session && !two.oldAlive);
  for (const [name, page] of pages) {
    await closePanel(page);
    await run.showWorker(page, "builder");
    await run.wait(`one tab in ${name}`, 8000, async () => (await count(page, "builder")) === 1);
    check(`${name} has the same tabs as before`, JSON.stringify(await tabs(page)) === JSON.stringify(before) || page === narrow, JSON.stringify(await tabs(page)));
    await page.getByRole("tab", { name: /builder/ }).first().click();
  }
  await run.shot("reuse-1-second-task");
  await rows("one row works", [["oc two", "running"]]);
  await closeList();
  await finish("oc two");
  await rows("one free row", [["oc two", "free"]]);
  await run.shot("reuse-2-free");
  await closeList();
  for (const [name, page] of pages) {
    await run.openPanel(page);
    await run.wait(`${name} keeps both tasks`, 8000, async () => {
      await run.openClosed(page);
      return (await run.status(page, 1)) === "Done" && (await run.status(page, 2)) === "Done";
    });
    const text = (await run.panel(page).innerText()).replace(/\s+/g, " ");
    check(`${name}: Tasks shows the free worker once and keeps both results`, text.split("Free").length === 2, text.slice(0, 300));
  }
  await run.shot("reuse-3-tasks");

  run.open("parallel");
  const three = await task("oc three");
  const four = await task("oc four");
  check("a third task still resumes the same session", three.resumed && three.session === one.session && !three.oldAlive);
  check("work beside a busy worker gets a second worker", !four.resumed && four.session !== one.session && (await answer("oc-parallel")).status === "starting");
  await rows("two workers run", [["oc three", "running"], ["oc four", "running"]]);
  await run.shot("reuse-4-two-workers");
  await closeList();
  await finish("oc three");
  await finish("oc four");

  run.open("claude");
  const first = await task("cc one");
  await finish("cc one");
  await task("cc more");
  await finish("cc more");
  const limit = await run.waitEvent("the limit answers", (e) => e.event === "limit", 20_000);
  check("the limit names the free worker first", limit.answer.status === "limit_reached" && /finished.*agent_assign/.test(limit.answer.advice), limit.answer.advice);
  // Clicks and scrolling are not typing.
  const inputs = () => run.events().filter((e) => e.event === "input" && e.head?.startsWith("cc"));
  await type(wide, "writer", () => wide.mouse.wheel(0, 200));
  await run.wait("the click reached the agent", 5000, async () => inputs().length > 0);
  check("the person only clicked and scrolled", inputs().every((e) => e.typed === 0));
  run.open("clicked");
  const second = await task("cc two");
  const assigned = await answer("cc-2");
  check("four open workers and a click do not stop a next task", assigned.sameTab === true && second.resumed && second.session === first.session && !second.oldAlive, JSON.stringify(assigned));
  await finish("cc two");
  await run.shot("reuse-5-claude");

  await type(wide, "writer", () => wide.keyboard.type("my own unsent text", { delay: 15 }));
  await run.wait("the text arrived", 5000, async () => inputs().reduce((sum, e) => sum + e.typed, 0) >= 18);
  run.open("typed");
  const third = await task("cc three");
  const own = await answer("cc-3");
  check("a worker with unsent text is left alone and the answer says why", own.sameTab === false && own.name === "writer-next" && /typed/.test(own.conversationReason), JSON.stringify(own));
  let alive = false;
  try { alive = process.kill(second.pid, 0); } catch {}
  check("its process and its text are still there", alive && !third.resumed);
  await run.wait("both tabs", 8000, async () => (await count(wide, "writer")) === 2);
  await run.shot("reuse-6-unsent-text");
  await finish("cc three");
  await rows("the last state", [["oc three", "free"], ["cc two", ""], ["cc three", "free"]]);
  await run.shot("reuse-7-end");
  const attached = run.events().filter((e) => e.event === "attached");
  check("a file outside is refused with the way out, and a missing one the same, by CLI and MCP",
    attached.length === 4 && attached.every((e) => /must exist in the workspace folder/.test(e.answer)) &&
    attached[0].answer === attached[1].answer && attached[2].answer === attached[3].answer, attached[0]?.answer);
  for (const [head, name] of [["oc one", "opencode"], ["cc one", "claude"]]) {
    const { run: seen } = run.events().find((e) => e.event === "completed" && e.label === head);
    check(`${name}: a file given by its full path is kept as the relative one`, seen.artifact === `out/${name}.md`, seen.artifact);
  }
  const errors = run.events().filter((e) => ["hook-failed", "error", "tool-error", "cli-failed"].includes(e.event));
  check("no stand-in had an error", errors.length === 0, JSON.stringify(errors.slice(0, 2)));
  const sessions = [...new Set(run.events().filter((e) => e.event === "task").map((e) => e.session))];
  const told = run.events().filter((e) => e.event === "answer" || e.event === "list" || e.event === "completed").map((e) => JSON.stringify(e)).join();
  const log = run.appLog ? (await import("node:fs")).readFileSync(run.appLog, "utf8") : "";
  check("no session id is told or logged", sessions.every((id) => !told.includes(id) && !log.includes(id)));
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
