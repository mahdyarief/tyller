import { check, fail } from "./lab-common.mjs";
import { sleep } from "./agents-tasks-helpers.mjs";

export async function freebuffFlow(run) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  for (const [name, page] of pages) {
    check(`${name}: plain HTTP, no navigator.clipboard`, await page.evaluate(() => !isSecureContext && navigator.clipboard === undefined));
  }
  const both = (what, id, want) => run.wait(what, 20_000, async () => {
    const seen = await Promise.all(pages.map(([, page]) => run.status(page, id)));
    if (seen.every((status) => status === want)) return true;
    throw new Error(`task ${id} shows ${seen.join(" and ")}`);
  }).then(() => check(what, true));
  const freebuff = (name) => run.events().filter((e) => e.agent === "freebuff" && e.event === name);

  await run.openPanel(narrow);
  await run.openPanel(wide);
  await run.startFixture(wide, "Codex");

  // The first task by the wide window, the follow-up by the narrow one.
  for (const [index, [label, page, tab]] of [["first", wide, "helper"], ["second", narrow, "helper"]].entries()) {
    const id = index + 1;
    const proposed = await run.waitEvent(`${label}: proposed`, (e) => e.event === "proposed" && e.label === label, 40_000);
    check(`${label}: the coordinator hears that a person approves`, /^Nothing has run yet\. A person must approve the worker/.test(proposed.next ?? ""), proposed.next);
    const bar = page.getByRole("region", { name: "Approval", exact: true });
    await run.wait(`${label}: the bar asks`, 10_000, () => bar.isVisible());
    await run.wait(`${label}: the bar shows freebuff-auth run auto`, 10_000, async () => {
      const text = await bar.innerText();
      if (text.includes("freebuff-auth run auto")) return true;
      const details = bar.getByRole("button", { name: /Review|Details|Show/ }).first();
      if (await details.count()) await details.click();
      throw new Error(text.replace(/\s+/g, " ").slice(0, 200));
    });
    check(`${label}: the bar shows freebuff-auth run auto`, true);
    await run.shot(`freebuff-${id}a-approve`);
    const approval = await run.approveIn(page);
    if (index === 1) {
      // 4cea2471 forbids moving a live CLI into the next task's separate checkout.
      check("the second worktree cannot take over a live CLI",
        approval.error?.startsWith("The previous worker is still running."), approval.error);
      check("the refusal neither starts a CLI nor types into the first one",
        freebuff("started").length === 1 && freebuff("input").length === run.inputsBefore);
      await run.shot("freebuff-2-live-worktree");
      break;
    }
    if (approval.error) fail(`${label}: approval refused: ${approval.error}`);
    await run.wait(`${label}: the stand-in runs`, 15_000, async () => freebuff("started").length === 1);
    check(`${label}: started as run auto`, freebuff("started").at(-1).argv.join(" ") === "run auto");
    await both(`${label}: Needs you in both windows`, id, "Needs you");
    await run.openPanel(page);
    const row = run.panel(page).locator(`article[data-task-id="${id}"]`);
    const note = await run.noteText(page, id);
    check(`${label}: says where to paste`, note === `Copy the task, then ${page === narrow ? "paste it and press Enter" : "press Ctrl+V and Enter"} in "${tab}".`, note);
    const copy = row.getByRole("button", { name: "Copy prompt and open tab", exact: true });
    check(`${label}: one main button`, (await copy.count()) === 1);
    for (const other of ["Copy", "Open tab", "I pasted it", "Stop worker", "Take over"]) {
      check(`${label}: no ${other} beside it`, (await row.getByRole("button", { name: other, exact: true }).count()) === 0);
    }
    await row.locator(".agents-task-title").click();
    const shown = await row.locator("pre").textContent();
    await row.locator(".agents-task-title").click();
    const told = await run.waitEvent(`${label}: the coordinator hears that a person pastes`, (e) =>
      e.event === "wait-return" && e.label === label && e.status === "waiting_paste", 20_000);
    check(`${label}: next says so once and to keep waiting`, (told.next ?? "").split("pastes it").length === 2 && /do not end your turn/.test(told.next), told.next);
    // Long enough for a wrong automatic paste to show up.
    await sleep(4000);
    const before = freebuff("input").length;
    check(`${label}: nothing was typed into Freebuff`, before === 0 || (index === 1 && before === run.inputsBefore), String(before));
    await run.shot(`freebuff-${id}b-copy`);
    await copy.click();
    if (page === narrow) await run.panel(page).waitFor({ state: "hidden", timeout: 5000 });
    await run.wait(`${label}: the keyboard is in the terminal`, 5000, () =>
      page.evaluate(() => document.activeElement?.getAttribute("aria-label") === "Terminal input"));
    await sleep(1500); // the tab's terminal takes its size; a wrong paste shows up
    check(`${label}: the button itself sent no byte`, freebuff("input").length === before);
    await run.shot(`freebuff-${id}b2-opened`);
    // An Enter for Freebuff's own start screen, then the paste, then its Enter.
    const still = async (why) => {
      const seen = freebuff("input").length;
      await sleep(1500);
      check(`${label}: ${why} keeps the card`, seen === freebuff("input").length && (await run.status(narrow === page ? wide : page, id)) === "Needs you");
      return seen;
    };
    await page.keyboard.press("Enter");
    await run.wait(`${label}: the lone Enter arrived`, 8000, async () => freebuff("input").length > before);
    const entered = await still("an Enter without the task");
    await page.keyboard.press("Control+V");
    await run.wait(`${label}: the paste arrived`, 8000, async () => freebuff("input").length > entered);
    await still("a paste without Enter");
    await page.keyboard.press("Enter");
    const task = await run.wait(`${label}: the task arrived`, 8000, async () => freebuff("task")[index]);
    const plain = (text) => text.replace(/\r\n?/g, "\n").trim();
    check(`${label}: the whole task arrived`, plain(task.text) === plain(shown), `${task.text.length} characters`);
    check(`${label}: the text names the exact tyller-cli`, /^"\/.*tyller-cli"$/.test(task.program ?? ""), task.program);
    await run.openPanel(page);
    await both(`${label}: In progress after Enter, without another click`, id, "In progress");
    check(`${label}: before the worker's first call`, !freebuff("ran").some((e) => e.at >= task.at));
    const menu = async (name) => {
      await row.getByRole("button", { name: /^More:/ }).click();
      await page.getByRole("menuitem", { name: "Open tab", exact: true }).waitFor({ timeout: 5000 });
      const items = (await page.getByRole("menuitem").allInnerTexts()).map((item) => item.trim());
      check(`${label}: ${name}`, items.includes("Copy & open tab") && !items.includes("Message"), items.join(", "));
      await run.shot(`freebuff-${id}c-working`);
      await page.keyboard.press("Escape");
    };
    await menu("the menu still copies the task and has no message");
    const noForm = async (when) => {
      for (const [name, other] of pages) {
        await run.openPanel(other);
        check(`${label}: no message field ${when} in ${name}`, (await run.panel(other).getByRole("textbox").count()) === 0);
      }
    };
    await noForm("while it works");
    run.open(`call-${label}`);
    await run.wait(`${label}: its first call worked`, 8000, async () => freebuff("ran").some((e) => e.at >= task.at && e.ok));
    if (id === 1) {
      run.open(`ask-${label}`);
      await both(`${label}: its question needs the person`, id, "Needs you");
      await noForm("for its question");
      const text = (await row.innerText()).replace(/\s+/g, " ");
      check(`${label}: the row shows the question and Open tab once`, text.includes("Question: Which icon do you mean?") && (await row.getByRole("button", { name: "Open tab", exact: true }).count()) === 1, text);
      await run.shot(`freebuff-${id}c2-asks`);
      await row.getByRole("button", { name: "Open tab", exact: true }).click();
      await run.wait(`${label}: the keyboard is in the terminal again`, 5000, () =>
        page.evaluate(() => document.activeElement?.getAttribute("aria-label") === "Terminal input"));
      await page.keyboard.type("the blue one");
      await page.keyboard.press("Enter");
      await run.wait(`${label}: the answer arrived`, 8000, async () => freebuff("answered").length === 1);
    }
    run.open(`report-${label}`);
    await both(`${label}: Waiting after the report`, id, "Waiting");
    run.open(`complete-${label}`);
    await run.waitEvent(`${label}: completed`, (e) => e.event === "completed" && e.label === label, 20_000);
    for (const [name, other] of pages) {
      await run.wait(`${label}: Done in ${name}`, 10_000, async () => {
        await run.openClosed(other);
        return (await run.status(other, id)) === "Done";
      });
    }
    check(`${label}: Done in both windows`, true);
    await run.shot(`freebuff-${id}d-done`);
    run.inputsBefore = freebuff("input").length;
  }
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
