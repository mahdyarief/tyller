// agents-tasks.mjs --case small: a task whose approval request is lost in a
// restart stops asking, a Space with tabs is deleted only after a question,
// and a new tab of the device takes the Space of the tab that was closed.

export async function smallFlow(run, check) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];

  await run.openPanel(wide);
  await run.choose(wide, "Coordinator agent", "Codex");
  await run.panel(wide).getByRole("button", { name: "Start", exact: true }).click();
  const ready = await run.waitEvent("the coordinator's two tasks", (e) => e.event === "small-ready");
  check("a worker is proposed and both tasks need the person", ready.status === "pending_review" && ready.ok, JSON.stringify(ready));
  await run.wait("both tasks ask", 10_000, async () =>
    (await run.status(wide, 1)) === "Needs you" && (await run.status(wide, 2)) === "Needs you");
  await run.shot("small-1-asks");
  await wide.waitForTimeout(4500); // the workspace file is saved 3 s after a change
  await run.stopApp();
  await run.startApp({ label: "app-restart" });
  for (const [name, page] of pages) {
    await page.goto(`${run.base}/app/`);
    await run.waitAppReady(page, name);
  }
  await run.alignWindows(wide, narrow);
  for (const [name, page] of pages) {
    await run.openPanel(page);
    await run.wait(`${name}: the task of the lost request waits`, 10_000, async () => (await run.status(page, 1)) === "Waiting");
    const note = await run.noteText(page, 1);
    check(`${name}: the task says that the request expired`, note === "Approval request expired", note);
    const question = await run.noteText(page, 2);
    check(`${name}: the question waits too, with its text`, (await run.status(page, 2)) === "Waiting" && question === "Needs an answer 2", question);
  }
  await run.shot("small-2-expired");

  const latest = (tag) => run.workspaceFrames.findLast((frame) => frame.label === tag && frame.activeId);
  const names = (tag) => latest(tag).spaces.map((space) => space.name);
  for (const [name, page] of pages) {
    await run.panel(page).getByRole("button", { name: "Close", exact: true }).click();
    const list = page.getByRole("dialog", { name: "Spaces", exact: true });
    const open = async () => {
      if (!(await list.isVisible())) await page.locator('button[title^="Spaces"]').first().click();
      await list.waitFor();
    };
    const before = names(name);
    await open();
    await list.getByRole("button", { name: "New space", exact: true }).click();
    const made = await run.wait(`${name}: a new Space`, 10_000, async () => latest(name).spaces.find((space) => !before.includes(space.name)));
    await run.wait(`${name}: its first tab`, 15_000, async () => (await page.getByRole("tab").count()) > 0);
    // Its terminal takes the focus, which closes the list.
    await page.locator("canvas:visible").first().waitFor();
    await page.waitForTimeout(1000);
    const remove = async () => {
      await open();
      const row = list.locator("[data-space-id], div").filter({ hasText: made.name }).filter({ has: page.getByLabel("Delete space") }).last();
      await row.hover();
      await row.getByLabel("Delete space").click();
      const ask = page.getByRole("alertdialog", { name: "Delete Space?" });
      await ask.waitFor();
      return ask;
    };
    let ask = await remove();
    const text = await ask.innerText();
    check(`${name}: deleting it names the Space and its tabs`, text.includes(`"${made.name}" has 1 open tab.`), text.replace(/\s+/g, " "));
    await run.shot(`small-3-delete-${name}`);
    await ask.getByRole("button", { name: "Cancel", exact: true }).click();
    await page.waitForTimeout(500);
    check(`${name}: Cancel keeps it`, names(name).includes(made.name));
    ask = await remove();
    await ask.getByRole("button", { name: "Delete", exact: true }).click();
    await run.wait(`${name}: it is gone`, 10_000, async () => !names(name).includes(made.name));
    check(`${name}: Delete removes it`, true);
    await run.wait(`${name}: another Space is shown`, 10_000, async () => (await page.getByRole("tab").count()) > 0);
    check(`${name}: the page goes on with another Space`, true);
  }

  // The wide tab is closed; a phone tab reloads itself later in just this way.
  await narrow.close();
  await run.selectSpace(wide, "wide", "default");
  const count = names("wide").length;
  await wide.goto("about:blank");
  await wide.waitForTimeout(3000);
  const next = await run.newPage(run.contexts.wide, "next");
  await next.goto(`${run.base}/app/`);
  await run.waitAppReady(next, "next");
  await next.waitForTimeout(1500);
  const label = (page) => page.evaluate(() => globalThis.__TAURI_INTERNALS__.metadata.currentWindow.label);
  const shows = async (tag, page) => {
    const mine = await label(page);
    return latest(tag).spaces.filter((space) => space.view === mine).map((space) => space.id);
  };
  check("a new tab takes the closed tab's Space, without a new one", names("next").length === count && (await shows("next", next)).includes("default"), names("next").join());

  await wide.goto(`${run.base}/app/`);
  const ask = wide.getByRole("alertdialog", { name: "Default is open in another tab on this browser" });
  await ask.waitFor();
  await wide.waitForTimeout(1500);
  check("the first tab says so when it is back, and makes no Space", names("wide").length === count && (await shows("wide", wide)).length === 0, names("wide").join());
  run.shown = { wide, narrow: next };
  await run.shot("small-4-woken", run.shown);
  await wide.setViewportSize({ width: 390, height: 844 });
  await run.shot("small-4-woken-390", run.shown);
  const inside = await ask.evaluate((el) => [...el.querySelectorAll("button")].every((button) => {
    const box = button.getBoundingClientRect();
    return box.x >= 0 && box.right <= innerWidth && box.bottom <= innerHeight;
  }));
  check("both choices fit at 390 px", inside);
  await wide.setViewportSize({ width: 1440, height: 900 });
  await ask.getByRole("button", { name: "New space", exact: true }).click();
  await run.wait("the first tab has a Space of its own", 10_000, async () => (await shows("wide", wide)).length === 1);
  check("New space gives it one, and the other tab keeps its own", names("wide").length === count + 1 && (await shows("next", next)).includes("default"));
  await wide.goto("about:blank");
  await wide.goto(`${run.base}/app/`);
  await run.waitAppReady(wide, "wide again");
  await wide.waitForTimeout(1000);
  check("a reload keeps that Space and asks nothing", names("wide").length === count + 1 && !(await wide.getByRole("alertdialog").isVisible()));
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
