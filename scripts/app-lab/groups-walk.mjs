// agents-tasks.mjs --case groups-walk | groups-walk-phone (#565): one person's sitting with main
// tabs on one page: a Space with old tabs, a second main tab, sub tabs, split, maximize, a
// coordinator with three workers, go to tab, Close all, reload. Pictures of each step in light and dark.
import fs from "node:fs";
import path from "node:path";
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const OLD = ["notes", "build", "server"];

/** The Space as a build before the main tabs wrote it: tabs, and nothing about groups. */
export function prepareWalk(run, baseId) {
  const tab = (customTitle) => ({ kind: "terminal", customTitle, tree: { kind: "leaf", cwd: run.home, active: true } });
  const store = {
    schemaVersion: 1, version: 1, activeId: "default",
    spaces: [{ id: "default", name: "Default", root: run.home, env: { kind: "local" }, createdAt: 1, updatedAt: 1 }],
    "state:default": { activeTabIndex: 0, tabs: OLD.map(tab) },
  };
  for (const id of ["io.github.mahdyarief.tyller", "io.github.mahdyarief.tyller.dy", baseId]) {
    const data = path.join(run.root, "xdg/data", id);
    fs.mkdirSync(data, { recursive: true });
    fs.writeFileSync(path.join(data, "tyller-spaces.json"), JSON.stringify(store));
  }
}

export async function walkFlow(run, check, { phone = false } = {}) {
  const page = phone ? run.narrow : run.wide;
  const width = phone ? 390 : 1440;
  const press = (target) => (phone ? target.tap() : target.click());
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  const look = () => page.evaluate(() => {
    const seen = (e) => e.getClientRects().length > 0;
    const read = (list) => [...(list?.querySelectorAll("[data-tab-id]") ?? [])].map((e) => ({ name: e.querySelector("[role=tab]")?.textContent.trim(), on: e.dataset.tabActive === "true" }));
    return {
      main: read([...document.querySelectorAll('[role=tablist][aria-label="Main tabs"]')].find(seen)),
      cards: [...document.querySelectorAll("[data-card]")].filter(seen).map((card) => read(card.querySelector("[role=tablist]"))),
      keys: document.activeElement?.getAttribute("aria-label") === "Terminal input",
      over: document.documentElement.scrollWidth - innerWidth,
    };
  });
  const names = (tabs) => tabs.map((tab) => tab.name);
  const front = (tabs) => tabs.find((tab) => tab.on)?.name;
  const until = (what, test, ms = 15_000) => run.wait(what, ms, async () => {
    const now = await look();
    if (test(now)) return now;
    throw new Error(JSON.stringify(now));
  });
  let step = 0;
  const shot = async (name) => {
    // Whatever stands beside it, the main tab in front shows some of its name.
    const room = await page.evaluate(() => {
      const list = [...document.querySelectorAll('[role=tablist][aria-label="Main tabs"]')].find((e) => e.getClientRects().length);
      return list?.querySelector("[data-tab-active] [role=tab] > span.truncate")?.getBoundingClientRect().width;
    });
    if (room !== undefined) check(`${name}: the main tab in front shows its name`, room >= 12, `${Math.round(room)} px`);
    // And it is in view, also after a badge beside the strip took room.
    const inView = await page.evaluate(() => {
      const list = [...document.querySelectorAll('[role=tablist][aria-label="Main tabs"]')].find((e) => e.getClientRects().length);
      const tab = list?.querySelector("[data-tab-active]")?.getBoundingClientRect();
      if (!tab) return;
      const strip = list.parentElement.parentElement.getBoundingClientRect(), plus = document.querySelector('[aria-label="New main tab"]').getBoundingClientRect();
      return { ok: tab.left >= strip.left - 1 && tab.right <= plus.left + 1, left: tab.left - strip.left, right: plus.left - tab.right };
    });
    if (inView) check(`${name}: the main tab in front is in view`, inView.ok, JSON.stringify(inView));
    fs.mkdirSync(run.options.out, { recursive: true });
    for (const scheme of ["light", "dark"]) {
      await page.emulateMedia({ colorScheme: scheme });
      await page.evaluate((dark) => document.documentElement.classList.toggle("dark", dark), scheme === "dark");
      await sleep(400);
      await page.screenshot({ path: path.join(run.options.out, `${step}-${name}-${width}-${scheme}.png`) });
    }
    step++;
    const { over } = await look();
    check(`${name}: nothing is wider than the page`, over <= 0, String(over));
  };
  const mainTab = (name) => page.getByRole("tablist", { name: "Main tabs" }).getByRole("tab", { name, exact: true });
  const cards = page.locator("[data-card]").filter({ visible: true });
  // A new terminal takes the keyboard a moment after it appears, and that closes an open menu.
  const settled = async () => {
    await run.wait("the terminals are open", 15_000, () => page.evaluate(() => [...document.querySelectorAll("[data-terminal-drop-leaf]")].filter((e) => e.getClientRects().length).every((e) => e.querySelector("canvas") && !/Opening terminal/.test(e.textContent))));
    await sleep(700);
  };
  const closePanel = async () => {
    const panel = run.panel(page);
    if (await panel.isVisible().catch(() => false)) await press(panel.getByRole("button", { name: "Close", exact: true }));
  };

  if (phone) {
    // One device: the Space is this page's own, so a reload finds it again.
    const taken = await run.invokeWithStamp(page, "narrow", "workspace_set_space_view", { spaceId: "default" });
    check("the phone takes the Space", !taken.error, taken.error);
    const shown = await run.selectSpace(page, "narrow", "default");
    check("and shows it", !shown.error, shown.error);
  }
  // 1. The Space with old tabs: each is a main tab of its own.
  await until("the old tabs", (now) => same(names(now.main), OLD));
  await settled();
  check("each old tab is a main tab, in its old order", true, OLD.join(" · "));
  await shot("old-tabs");

  // 2. A second main tab with sub tabs.
  await press(page.getByRole("button", { name: "New main tab", exact: true }));
  const made = await until("the new main tab in front", (now) => now.main.length === 4 && now.main[3].on);
  const own = made.main[3].name;
  for (const n of [2, 3]) {
    await settled();
    await press(cards.first().getByRole("button", { name: "New tab", exact: true }));
    await press(page.getByRole("menuitem", { name: /^Terminal/ }).first());
    await until(`${n} sub tabs`, (now) => now.cards.flat().length === n);
  }
  check("sub tabs join the main tab", (await look()).main.length === 4, own);
  await settled();
  await shot("sub-tabs");

  // 3. Split and maximize with the buttons; a phone has none.
  if (phone) {
    check("a phone has no split buttons", (await page.getByRole("button", { name: /^Split (right|down)$/ }).count()) === 0);
  } else {
    await press(cards.first().getByRole("button", { name: "Split right", exact: true }));
    await until("two cards", (now) => now.cards.length === 2);
    await settled();
    await press(cards.last().getByRole("button", { name: "Split down", exact: true }));
    const split = await until("three cards", (now) => now.cards.length === 3);
    await settled();
    await shot("split");
    await press(cards.first().getByRole("button", { name: "Maximize pane", exact: true }));
    await until("one card", (now) => now.cards.length === 1);
    await sleep(500);
    await shot("maximized");
    await press(cards.first().getByRole("button", { name: "Restore panes", exact: true }));
    await until("the same three cards", (now) => same(now.cards.map(names), split.cards.map(names)));
    check("split, maximize and restore", true);
  }

  // 4. The coordinator and three workers, while the person types in the main tab they made.
  const panel = await run.openPanel(page);
  await run.choose(page, "Coordinator agent", "Codex");
  await press(panel.getByRole("button", { name: "Start", exact: true }));
  await run.waitEvent("the coordinator runs", (e) => e.event === "mcp-tools" && e.role === "coordinator", 40_000);
  await closePanel();
  const base = [...OLD, own, "coordinator"];
  await until("the coordinator has a main tab of its own", (now) => same(names(now.main), base));
  await press(mainTab(own));
  await until("the own main tab", (now) => front(now.main) === own);
  await sleep(500);
  const terminal = page.locator("[data-terminal-drop-leaf]").filter({ visible: true }).first();
  const type = async (text) => {
    if (!(await look()).keys) await press(terminal);
    await until("the keyboard is in the terminal", (now) => now.keys);
    await page.keyboard.type(text, { delay: 15 });
  };
  await type("cat > typed.txt\n");
  await sleep(500);
  let sent = "";
  const moved = [];
  const line = async (text) => {
    await type(text);
    sent += text;
    const now = await look();
    if (!now.keys || front(now.main) !== own) moved.push(now);
  };
  const bar = page.getByRole("region", { name: "Approval", exact: true });
  for (const [n, head, want] of [[1, "g one", ["OpenCode"]], [2, "g codex", ["OpenCode", "Codex"]], [3, "g two", ["OpenCode", "Codex"]]]) {
    run.open(`spawn-${n}`);
    await line(`before ${n}\n`);
    await bar.getByRole("button", { name: "Approve 1", exact: true }).waitFor();
    await run.reachable(page, "Approve 1", `worker ${n}`);
    await line(`asked ${n}\n`);
    if (n === 1) await shot("approval");
    const outcome = await run.approveIn(page);
    check(`the bar starts worker ${n}`, !outcome.error, outcome.error ?? head);
    await line(`started ${n}\n`);
    await run.waitEvent(`${head} runs`, (e) => e.event === "task" && e.head === head, 40_000);
    await until(`the strip after worker ${n}`, (now) => same(names(now.main), [...base, ...want]));
  }
  await page.keyboard.press("Control+D");
  await sleep(500);
  const file = path.join(run.home, "typed.txt");
  check("every line typed meanwhile is in the person's file", fs.existsSync(file) && fs.readFileSync(file, "utf8") === sent, `${sent.length} characters`);
  check("the main tab in front never moved", moved.length === 0, JSON.stringify(moved.slice(0, 2)));
  await shot("workers");

  // 5. Go to tab, from the Agents panel.
  await run.openPanel(page);
  const row = run.panel(page).locator("article[data-task-id]").filter({ has: page.locator("[data-task-title]", { hasText: "g one" }) });
  const head = row.locator("button[aria-expanded]").filter({ has: page.locator("[data-task-title]") });
  if ((await head.getAttribute("aria-expanded")) !== "true") await press(head);
  await sleep(300);
  await shot("agents-panel");
  await press(row.getByRole("button", { name: "Open tab", exact: true }));
  const there = await until("go to tab", (now) => front(now.main) === "OpenCode" && front(now.cards[0] ?? []) === "one");
  check("the two opencode workers are the sub tabs of OpenCode", same(there.cards.map(names), [["one", "two"]]), JSON.stringify(there.cards));
  await closePanel();
  await settled();
  // The strip scrolls to the main tab in front: its name ends before the +, not under it.
  const place = await page.evaluate(() => {
    const list = [...document.querySelectorAll('[role=tablist][aria-label="Main tabs"]')].find((e) => e.getClientRects().length);
    const tab = list.querySelector("[data-tab-active]").getBoundingClientRect(), plus = document.querySelector('[aria-label="New main tab"]').getBoundingClientRect(), strip = list.parentElement.parentElement.getBoundingClientRect();
    return { left: Math.round(tab.left - strip.left), right: Math.round(plus.left - tab.right) };
  });
  check("the main tab in front is not under the +", place.right >= 0 && place.left >= -1, JSON.stringify(place));
  await shot("go-to-tab");

  // 6. Close all, with the question.
  await mainTab("OpenCode").click({ button: "right" });
  await press(page.getByRole("menuitem", { name: "Close all", exact: true }));
  const question = page.getByRole("alertdialog").or(page.getByRole("dialog", { name: /close/i }));
  await question.waitFor();
  check("Close all asks first", true, (await question.innerText()).replace(/\s+/g, " ").slice(0, 160));
  await sleep(300);
  await shot("close-all");
  await press(question.getByRole("button", { name: /close|terminate|kill/i }).last());
  await until("OpenCode is gone, the rest stays", (now) => same(names(now.main), [...base, "Codex"]));
  check("Close all closes that main tab alone", true);

  // 7. The same picture after a reload.
  await press(mainTab(own));
  await until("the own main tab", (now) => front(now.main) === own);
  await settled();
  const before = await look();
  // The last sub tab made was in front before Close all brought another main tab up.
  if (phone) check("the main tab comes back on its own last sub tab", before.cards[0].at(-1).on, JSON.stringify(before.cards));
  await shot("before-reload");
  await page.reload();
  await run.waitAppReady(page, "after the reload");
  await until("the strip after the reload", (now) => now.main.length === before.main.length, 30_000);
  await settled();
  await sleep(1500);
  const after = await look();
  await shot("after-reload");
  // A reloaded page starts on the sub tab the desktop has in front, so the phone's may differ.
  const kept = (now) => [now.main, phone ? now.cards.map(names) : now.cards];
  check("the same main tabs, cards and sub tabs after a reload", same(kept(after), kept(before)), JSON.stringify({ before: [before.main, before.cards], after: [after.main, after.cards] }));
  const errors = run.events().filter((e) => ["hook-failed", "error", "tool-error", "cli-failed"].includes(e.event));
  check("no stand-in had an error", errors.length === 0, JSON.stringify(errors.slice(0, 2)));
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
