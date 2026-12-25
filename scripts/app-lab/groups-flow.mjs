// agents-tasks.mjs --case groups (#565, part 4): one main tab per provider. The person types in
// another tab of the wide page all the time; the phone page approves.
import fs from "node:fs";
import path from "node:path";
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

export async function groupsFlow(run, check) {
  const { wide, narrow } = run;
  const read = (page) => page.evaluate(() => {
    const of = (label) => [...document.querySelectorAll(`[role=tablist][aria-label="${label}"]`)].filter((l) => l.getClientRects().length)
      .map((l) => [...l.querySelectorAll("[data-tab-id]")].map((e) => ({ id: e.dataset.tabId, name: e.querySelector("[role=tab]")?.textContent.trim(), on: e.dataset.tabActive === "true" })));
    return { main: of("Main tabs")[0] ?? [], row: of("Workspace tabs").flat(), keys: document.activeElement?.getAttribute("aria-label") === "Terminal input" };
  });
  const names = (tabs) => tabs.map((tab) => tab.name);
  const front = (tabs) => tabs.find((tab) => tab.on)?.name;
  const strip = (page, want, what) => run.wait(what, 10_000, async () => {
    const seen = names((await read(page)).main);
    if (JSON.stringify(seen) === JSON.stringify(want)) return true;
    throw new Error(JSON.stringify(seen));
  }).then(() => check(what, true, want.join(" · ")));
  const answer = async (label) => (await run.waitEvent(`answer ${label}`, (e) => e.event === "answer" && e.label === label, 40_000)).answer;
  const task = (head) => run.waitEvent(`${head} runs`, (e) => e.event === "task" && e.head === head, 40_000);
  const closePanel = async (page) => {
    const panel = run.panel(page);
    if (await panel.isVisible().catch(() => false)) await panel.getByRole("button", { name: "Close", exact: true }).click();
  };
  const bar = (page) => page.getByRole("region", { name: "Approval", exact: true });
  const mainTab = (page, name) => page.getByRole("tablist", { name: "Main tabs" }).getByRole("tab", { name, exact: true });
  const rowTab = (page, name) => page.getByRole("tablist", { name: "Workspace tabs" }).getByRole("tab", { name, exact: true }).filter({ visible: true });

  const own = names((await read(wide)).main);
  check("one main tab before the start", own.length === 1, own.join());
  const panel = await run.openPanel(wide);
  await run.choose(wide, "Coordinator agent", "Codex");
  await panel.getByRole("button", { name: "Start", exact: true }).click();
  await run.waitEvent("the coordinator runs", (e) => e.event === "mcp-tools" && e.role === "coordinator", 40_000);
  await strip(wide, [...own, "coordinator"], "the coordinator has a main tab of its own");
  await closePanel(wide);

  // The person's own terminal, with a program that keeps what is typed.
  await mainTab(wide, own[0]).click();
  await run.wait("the keyboard is in the person's terminal", 10_000, async () => {
    await wide.mouse.click(700, 500); await sleep(400);
    return (await read(wide)).keys;
  });
  await wide.keyboard.type("cat > typed.txt\n", { delay: 15 });
  await sleep(500);
  let typing = true, sent = "", lost = [];
  const typist = (async () => {
    for (let n = 0; typing; n++) {
      const text = `${n},${n % 12 === 11 ? "\n" : ""}`;
      await wide.keyboard.type(text, { delay: 10 }); sent += text;
      const now = await read(wide);
      if (!now.keys || front(now.main) !== own[0]) lost.push({ n, keys: now.keys, main: front(now.main) });
      await sleep(40);
    }
  })().catch((error) => { if (typing) lost.push({ error: error.message }); });

  let shown = 0;
  const start = async (n, head, want) => {
    run.open(`spawn-${n}`);
    await bar(narrow).getByRole("button", { name: "Approve 1", exact: true }).waitFor({ timeout: 15_000 });
    if (n === 1) { await run.reachable(narrow, "Approve 1", "phone"); await run.shot("1-approval"); }
    const outcome = await run.approveIn(narrow);
    check(`the approval bar starts worker ${n}`, !outcome.error, outcome.error ?? head);
    await task(head); shown++;
    await strip(wide, want, `the strip of the wide page after worker ${n}`);
  };
  await start(1, "g one", [...own, "coordinator", "OpenCode"]);
  await start(2, "g codex", [...own, "coordinator", "OpenCode", "Codex"]);
  await start(3, "g two", [...own, "coordinator", "OpenCode", "Codex"]);
  await strip(narrow, [...own, "coordinator", "OpenCode", "Codex"], "the strip of the phone page");
  await start(4, "g four", [...own, "coordinator", "OpenCode", "Codex"]);
  run.open("spawn-5");
  // Asked first, as every worker; the host refuses when the person approves it.
  await answer("s-5");
  await bar(narrow).getByRole("button", { name: "Approve 1", exact: true }).waitFor({ timeout: 15_000 });
  const fifth = await run.approveIn(narrow);
  check("a fifth worker is refused", /Four workers are already open/.test(fifth.error ?? ""), fifth.error ?? "it started");
  await run.shot("2-fifth");
  await bar(narrow).getByRole("button", { name: "Decline", exact: true }).click();
  await sleep(800);
  check("it left no tab and never ran", (await read(wide)).main.length === own.length + 3 && !run.events().some((e) => e.event === "task" && e.head === "g five"));
  await run.shot("3-four-workers");
  typing = false; await typist;
  await wide.keyboard.type("\n"); await wide.keyboard.press("Control+D"); await sleep(500);
  const typed = path.join(run.home, "typed.txt");
  check("every key typed meanwhile is in the person's file", fs.existsSync(typed) && fs.readFileSync(typed, "utf8") === `${sent}\n`, `${sent.length} characters during ${shown} starts`);
  check("focus and the main tab in front never moved", lost.length === 0, JSON.stringify(lost.slice(0, 3)));

  // Go to tab from the Agents panel, to a sub tab that is not on screen.
  const goTo = async (page, where, title, main, sub) => {
    const before = await read(page);
    await run.openPanel(page);
    const row = run.panel(page).locator("article[data-task-id]").filter({ has: page.locator("[data-task-title]", { hasText: title }) });
    const head = row.locator("button[aria-expanded]").filter({ has: page.locator("[data-task-title]") });
    if ((await head.getAttribute("aria-expanded")) !== "true") await head.click();
    await row.getByRole("button", { name: "Open tab", exact: true }).click();
    await run.wait(`${where}: go to tab shows ${sub}`, 10_000, async () => {
      const now = await read(page);
      if (front(now.main) === main && front(now.row) === sub) return true;
      throw new Error(JSON.stringify(now));
    });
    check(`${where}: go to tab reaches ${main} / ${sub}`, front(before.row) !== sub, `from ${front(before.main)} / ${front(before.row)}`);
    await closePanel(page);
  };
  for (const [where, page] of [["1440", wide], ["390", narrow]]) {
    await goTo(page, where, "g two", "OpenCode", "two");
    await goTo(page, where, "g one", "OpenCode", "one");
    const now = await read(page);
    check(`${where}: OpenCode has two sub tabs`, JSON.stringify(names(now.row)) === JSON.stringify(["one", "two"]), names(now.row).join(" · "));
    const over = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    check(`${where}: nothing is wider than the page`, over <= 0, String(over));
  }
  await run.shot("4-opencode");

  // The next task: same sub tab. With the person's text in it: a new one in the same main tab.
  const finish = async (head) => { const slug = head.replaceAll(" ", "-"); run.open(`report-${slug}`); run.open(`complete-${slug}`); await run.waitEvent(`${head} is complete`, (e) => e.event === "completed" && e.label === head, 40_000); };
  const assigned = async (label, head) => {
    run.open(label);
    const end = Date.now() + 40_000;
    while (!run.events().some((e) => e.event === "task" && e.head === head)) {
      if (Date.now() > end) throw new Error(`${head} did not start: ${JSON.stringify(run.events().filter((e) => e.event === "answer").at(-1))}`);
      if (await bar(narrow).getByRole("button", { name: "Approve 1", exact: true }).isVisible().catch(() => false)) await run.approveIn(narrow);
      await sleep(150);
    }
  };
  const before = (await read(wide)).row;
  await finish("g one");
  await assigned("assign-1", "g again");
  run.open("again-runs");
  await sleep(500);
  const after = (await read(wide)).row;
  check("the next task keeps the sub tab", JSON.stringify(after.map(({ id }) => id)) === JSON.stringify(before.map(({ id }) => id)), names(after).join(" · "));
  await run.wait("the keyboard is in the worker's terminal", 10_000, async () => { await wide.mouse.click(700, 500); await sleep(400); return (await read(wide)).keys; });
  await finish("g again");
  await wide.keyboard.type("my own unsent text", { delay: 15 });
  await run.wait("the text arrived", 5000, async () => run.events().filter((e) => e.event === "input" && e.head === "g again").reduce((sum, e) => sum + e.typed, 0) >= 18);
  // The coordinator asks to stop a worker whose task is already done: the bar asks for that too.
  await finish("g four");
  run.open("stop-four");
  const asked = await answer("stop-four");
  check("the coordinator's stop of a worker a person approved is asked", asked.status === "pending_confirmation", asked.status);
  const confirm = bar(narrow).getByRole("button", { name: "Confirm stop", exact: true });
  await confirm.waitFor({ timeout: 5000 });
  check("the approval bar asks for it", true);
  await run.shot("5-stop");
  await confirm.click();
  await bar(narrow).waitFor({ state: "hidden", timeout: 5000 });
  await sleep(1000);
  await assigned("assign-2", "g third");
  await run.wait("a new sub tab", 10_000, async () => (await read(wide)).row.length === 3);
  const last = await read(wide);
  check("a tab in the person's use is left, and the new one is in the same main tab", last.row.slice(0, 2).every((tab, n) => tab.id === before[n].id) && front(last.row) === "one", names(last.row).join(" · "));
  check("still one main tab per provider", names(last.main).filter((name) => name === "OpenCode").length === 1, names(last.main).join(" · "));
  await run.shot("6-reuse");
  const errors = run.events().filter((e) => ["hook-failed", "error", "tool-error", "cli-failed"].includes(e.event));
  check("no stand-in had an error", errors.length === 0, JSON.stringify(errors.slice(0, 2)));
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
