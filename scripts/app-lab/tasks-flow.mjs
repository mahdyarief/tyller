import fs from "node:fs";
import path from "node:path";
import { check, fail, firstLine, note, workerAction } from "./lab-common.mjs";
import { BASE_ID, TMP } from "./agents-tasks-helpers.mjs";

export async function flow(run) {
  const { wide, narrow } = run;
  // Check restart and cancellation even if the result editor fails to appear.
  const missingResults = [];
  const verifyResult = async step => {
    try {
      await run.openFile(wide, 1, step);
    } catch (error) {
      missingResults.push(step);
      console.error(`FAIL ${step}: ${error.message}`);
      await run.shot(`result-failed-${missingResults.length}`);
    }
  };
  const widePanel = await run.openPanel(wide);
  const narrowPanel = await run.openPanel(narrow);

  // Step 1: the fixture starts and writes two tasks.
  await workerAction(wide, { kind: "setApproval", mode: "ask" });
  await run.startFixture(wide, "Codex");
  await run.wait("step 1: two task_create calls", 30_000, async () => {
    const all = run.events().filter((e) => e.event === "created");
    return all.length >= 2 ? all[1] : null;
  });
  const second = run.events().filter((e) => e.event === "created")[1];
  const createdAt = second.at;
  let step1State = "";
  const shown = await run.wait("step 1: both windows show two Planned tasks", 2_000, async () => {
    const [a, b] = await Promise.all([run.status(wide, 1), run.status(narrow, 1)]);
    const [c, d] = await Promise.all([run.status(wide, 2), run.status(narrow, 2)]);
    step1State = `wide:1=${a},2=${c} narrow:1=${b},2=${d}`;
    return a === "Planned" && b === "Planned" && c === "Planned" && d === "Planned" ? { a } : null;
  }).catch(async (error) => {
    fail(`${error.message} (${step1State}; wide: ${firstLine(await run.panel(wide).innerText().catch(() => ""))} | narrow: ${firstLine(await run.panel(narrow).innerText().catch(() => ""))})`);
  });
  const elapsed = Date.now() - createdAt;
  check("step 1: both windows showed both tasks in Planned within 2 s, no reload", elapsed <= 2000, `${elapsed} ms`);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    check(`step 1: ${name} shows planned tasks under Planned`, (await run.panel(page).locator("h3", { hasText: "Planned" }).count()) > 0);
  }

  // Step 6: plain text and refused characters.
  const refused = await run.wait("step 6: direction characters are refused", 15_000, async () => {
    const list = run.events().filter((e) => e.event === "refused");
    return list.length >= 3 ? list : null;
  });
  check("step 6: three direction-character writes were refused", refused.length === 3, refused.map((e) => e.tool).join(","));
  check("step 6: nothing with a direction character was accepted", !run.events().some((e) => e.event === "refused-missed"));
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    const row = run.panel(page).locator('article[data-task-id="1"]');
    const title = await row.locator("[data-task-title]").innerText();
    const note = await row.locator("[data-task-note]").innerText();
    check(`step 6: ${name} shows the tag title as plain text`, title === "Fix <b>CSV</b> import", title);
    check(`step 6: ${name} shows the link note as plain text`, note === "See https://example.test/csv and <b>bold</b>", note.slice(0, 80));
    const injected = await row.locator("b, a, script").count();
    check(`step 6: ${name} built no HTML or link from task text`, injected === 0, `${injected} injected elements`);
  }

  // Step 2: one proposal makes the task Needs you; count 1; approve in the
  // narrow window.
  await run.wait("step 2: Needs you in both windows", 30_000, async () => {
    const [a, b] = await Promise.all([run.status(wide, 1), run.status(narrow, 1)]);
    return a === "Needs you" && b === "Needs you";
  });
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 2: ${name} badge catches up with Tasks`, 5000, async () => (await run.agentCount(page)) === 1);
    const count = await run.agentCount(page);
    check(`step 2: ${name} Coordinator count is 1`, count === 1, String(count));
    const bar = page.getByRole("region", { name: "Approval", exact: true });
    // The bar reads its own list, so it may follow the row by a moment.
    await run.wait(`step 2: ${name} approval bar asks`, 5_000, () => bar.isVisible());
    check(`step 2: ${name} approval bar asks`, true);
    await run.reachable(page, "Approve 1", `step 2: ${name}`);
    const text = (await bar.innerText().catch(() => "")).replace(/\s+/g, " ");
    check(`step 2: ${name} bar names the one worker`, /wants 1 worker|Start worker/.test(text), text.slice(0, 120));
    const note = await run.noteText(page, 1);
    const action = await bar.getByRole("button", { name: /^(Start worker|Approve 1)$/ }).innerText();
    check(`step 2: ${name} names the visible approval button`, note?.includes(action), note);
    check(`step 2: ${name} leaves the task Needs you`, (await run.groupLabel(page, 1)) === "Needs you" && /approve/i.test(note ?? ""), `${await run.groupLabel(page, 1)} ${note}`);
  }
  await run.shot("step2");

  const approval = await run.approveIn(narrow);
  if (approval.error) {
    const wire = (run.wireErrors ?? []).at(-1);
    fail(`step 2: the approval was refused: ${approval.error}${wire ? ` (host reply ${wire.code}: ${wire.message})` : ""}`);
  }
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 2: ${name} shows In progress after approval`, 10_000, async () =>
      (await run.status(page, 1)) === "In progress");
    check(`step 2: ${name} shows In progress after approval`, (await run.status(page, 1)) === "In progress");
    check(`step 2: ${name} Coordinator count is 0 after approval`, (await run.agentCount(page)) === 0, String(await run.agentCount(page)));
  }

  run.open("question");

  // Step 3: the worker asks a question; it is answered in the inbox (the
  // ordinary way), the worker goes on and reports done; the coordinator
  // checks it and completes the task.
  await run.wait("step 3: the question shows as Needs you in both windows", 30_000, async () => {
    const [a, b] = await Promise.all([run.status(wide, 1), run.status(narrow, 1)]);
    if (a !== "Needs you" || b !== "Needs you") return null;
    const text = await run.panel(wide).innerText();
    return text.includes("Which delimiter should the CSV import use?") ? true : null;
  });
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    const text = (await run.panel(page).innerText()).replace(/\s+/g, " ");
    check(`step 3: ${name} shows the question text`, text.includes("Which delimiter should the CSV import use?"));
  }
  // The question's bar must be in reach too, with the panel open.
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) await run.reachable(page, "Open tab", `step 3: ${name}`);
  await run.shot("step3");
  await narrow.getByRole("button", { name: "Open tab", exact: true }).last().click();
  await narrowPanel.waitFor({ state: "hidden", timeout: 5000 });
  await run.reachable(narrow, "Open tab", "step 3: narrow, panel closed");
  check("step 3: narrow Open tab uncovers the worker's terminal", true);
  await run.openPanel(narrow);
  run.open("answer");
  await run.waitEvent("step 3: the answer reached the worker inbox", (e) => e.event === "answered" && e.role === "worker", 20_000);
  await run.waitEvent("step 3: the worker reported done", (e) => e.event === "reported" && e.state === "done", 30_000);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    const task = run.panel(page).locator('article[data-task-id="1"]');
    await task.getByRole("button", { name: "Review result" }).waitFor();
    check(`step 3: ${name} shows the report for review`,
      await run.groupLabel(page, 1) === "Needs you" && (await task.innerText()).includes("CSV import fixed."));
  }
  await verifyResult("step 3: running worker");
  run.open("complete");
  await run.waitEvent("step 3: the coordinator completed the task", (e) => e.event === "completed", 20_000);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 3: ${name} shows task 1 Done in the closed group`, 10_000, async () => {
      await run.openClosed(page);
      return (await run.status(page, 1)) === "Done" && (await run.groupLabel(page, 1)) === "Finished";
    });
    check(`step 3: ${name} has task 1 in the closed group`, (await run.status(page, 1)) === "Done");
  }

  // Step 4: a person cancels task 2 in the wide window by keyboard only; the
  // coordinator's wait returns with it and its old-revision update gets
  // task_closed.
  const row2 = widePanel.locator('article[data-task-id="2"]');
  await row2.locator('button[aria-label^="Status:"]').focus();
  await wide.keyboard.press("Enter");
  await wide.getByRole("menu").waitFor({ timeout: 5000 });
  await wide.keyboard.press("End");
  await wide.keyboard.press("Enter");
  await run.waitEvent("step 4: the coordinator's wait woke on the canceled task", (e) => e.event === "update-after-cancel", 40_000);
  const refusedUpdate = run.events().find((e) => e.event === "update-after-cancel");
  check("step 4: updating a canceled task is refused with task_closed", refusedUpdate.ok === false && /task_closed/.test(refusedUpdate.reason ?? ""), JSON.stringify(refusedUpdate));
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 4: ${name} shows task 2 Canceled in the closed group`, 10_000, async () => {
      await run.openClosed(page);
      return (await run.status(page, 2)) === "Canceled" && (await run.groupLabel(page, 2)) === "Finished";
    });
  }

  // Step 5: a second worker runs; its task is canceled by the person. The
  // question comes first with focus on Back; after Cancel and stop the
  // worker's terminal ends and the task is Canceled.
  const proposed2 = await run.waitEvent("step 5: the coordinator proposed the second worker", (e) =>
    e.event === "proposed" && e.name === "frontend", 40_000);
  note(`step 5: proposed ${proposed2.name}`);
  await run.reachable(narrow, "Approve 1", "step 5: narrow");
  const approval2 = await run.approveIn(narrow);
  if (approval2.error) fail(`step 5: the approval of the second worker was refused: ${approval2.error}`);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 5: ${name} shows task 3 In progress`, 10_000, async () =>
      (await run.status(page, 3)) === "In progress");
  }
  await run.waitEvent("step 5: the second worker is running", (e) => e.event === "reported" && e.state === "progress" && /front end/i.test(e.task ?? ""), 20_000);
  const row3 = narrowPanel.locator('article[data-task-id="3"]');
  await row3.locator('button[aria-label^="Status:"]').focus();
  await narrow.keyboard.press("Enter");
  await narrow.getByRole("menu").waitFor({ timeout: 5000 });
  await narrow.keyboard.press("End");
  await narrow.keyboard.press("Enter");
  const confirm = await run.wait("step 5: the cancel question with focus on Back", 8000, async () => {
    const group = row3.getByRole("group", { name: "Confirm cancel task" });
    if (!(await group.isVisible().catch(() => false))) return null;
    const text = (await group.innerText()).replace(/\s+/g, " ");
    if (!/Cancel this task and stop frontend\? Unsaved work may be lost\./.test(text)) return { wrong: text };
    if (!(await narrow.evaluate(() => document.activeElement?.hasAttribute("data-back")))) return { wrong: "focus not on Back" };
    return { ok: true, text };
  });
  if (confirm.wrong) fail(`step 5: the question was wrong: ${confirm.wrong}`);
  await run.shot("step5");
  await narrow.keyboard.press("Shift+Tab");
  await narrow.keyboard.press("Enter");
  await run.wait("step 5: task 3 is Canceled in both windows", 15_000, async () => {
    for (const page of [wide, narrow]) {
      await run.openClosed(page);
      if ((await run.status(page, 3)) !== "Canceled") return null;
      if ((await run.groupLabel(page, 3)) !== "Finished") return null;
    }
    return true;
  });
  const pidText = fs.existsSync(path.join(run.logDir, "frontend.pid")) ? fs.readFileSync(path.join(run.logDir, "frontend.pid"), "utf8").trim() : "";
  const pid = Number(pidText);
  check("step 5: the second worker's pid was recorded", Number.isInteger(pid) && pid > 0, pidText);
  await run.wait("step 5: the second worker's terminal ended", 15_000, async () => {
    try { process.kill(pid, 0); return false; } catch { return true; }
  });

  // Step 7: the coordinator sets a task In progress, then the service
  // restarts on the same data.
  const ready = await run.waitEvent("step 7: the coordinator set a task In progress", (e) =>
    e.event === "ready-for-restart" && e.ok === true, 40_000);
  note(`step 7: task ${ready.task} In progress before restart`);
  await run.wait("step 7: both windows show task 4 In progress", 10_000, async () =>
    (await run.status(wide, 4)) === "In progress" && (await run.status(narrow, 4)) === "In progress");
  await run.stopApp();
  await run.startApp({ label: "app-restart" });
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.reload(page);
    await run.waitAppReady(page, name);
  }
  await run.alignWindows(wide, narrow);
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.openPanel(page);
  }
  for (const [name, page] of [["wide", wide], ["narrow", narrow]]) {
    await run.wait(`step 7: ${name} shows the tasks after restart`, 15_000, async () => {
      await run.openClosed(page);
      const statuses = await Promise.all([1, 2, 3, 4].map((id) => run.status(page, id)));
      return statuses[0] === "Done" && statuses[1] === "Canceled" && statuses[2] === "Canceled" && statuses[3] === "Needs you";
    });
    check(`step 7: ${name} shows task 4 under Needs you after restart`, (await run.groupLabel(page, 4)) === "Needs you",
      await run.groupLabel(page, 4));
    const note7 = await run.noteText(page, 4);
    check(`step 7: ${name} says "Worker disconnected. Check the terminal before restarting the task."`, note7 === "Worker disconnected. Check the terminal before restarting the task.", note7);
  }

  await verifyResult("step 7: ended worker after the restart");

  // Step 9, for each host's pages before they close: no New task button.
  const noNewTask = async (pages) => {
    for (const [name, page] of Object.entries(pages)) {
      const panel = await run.openPanel(page);
      const text = await panel.innerText();
      check(`step 9: no New task button in ${name}`, !/New task/i.test(text) && (await panel.getByRole("button", { name: /New task/i }).count()) === 0);
    }
  };
  await noNewTask({ wide, narrow });
  await Promise.all([wide.close(), narrow.close()]);

  // Step 8: the installed base version reads a copy of the same data; its run
  // history is complete; going back to the new build finds the tasks again.
  await run.stopApp(); // copy data at rest, not while the host writes it
  const copyRoot = path.join(TMP, `agents-tasks-${process.pid}-copy`);
  fs.rmSync(copyRoot, { recursive: true, force: true });
  fs.mkdirSync(copyRoot, { recursive: true });
  fs.cpSync(path.join(run.root, "xdg"), path.join(copyRoot, "xdg"), { recursive: true });
  fs.cpSync(run.home, path.join(copyRoot, "home"), { recursive: true });
  const copyEnv = {
    ...run.env,
    HOME: path.join(copyRoot, "home"),
    XDG_CONFIG_HOME: path.join(copyRoot, "xdg", "config"),
    XDG_DATA_HOME: path.join(copyRoot, "xdg", "data"),
    XDG_CACHE_HOME: path.join(copyRoot, "xdg", "cache"),
    XDG_STATE_HOME: path.join(copyRoot, "xdg", "state"),
    XDG_RUNTIME_DIR: path.join(copyRoot, "xdg", "run"),
  };
  // Asked from the folders the build under test has made, not assumed.
  const testedIds = new Set(["config", "data"].flatMap((dir) =>
    fs.readdirSync(path.join(copyRoot, "xdg", dir)).filter((name) => /^io\.github\.mahdyarief\.tyller(\.|$)/.test(name))));
  if (testedIds.size !== 1) throw new Error(`expected one app folder of the tested build, found: ${[...testedIds].join(", ") || "none"}`);
  const [testedId] = testedIds;
  const renameCopy = (from, to) => {
    if (from === to) return;
    for (const dir of ["config", "data", "cache", "state"]) {
      const source = path.join(copyRoot, "xdg", dir, from);
      if (!fs.existsSync(source)) continue;
      fs.rmSync(path.join(copyRoot, "xdg", dir, to), { recursive: true, force: true });
      fs.renameSync(source, path.join(copyRoot, "xdg", dir, to));
    }
  };
  renameCopy(testedId, BASE_ID);
  await run.startApp({ binary: run.options.base, web: false, env: copyEnv, root: copyRoot, label: "base" });
  const basePages = {};
  run.shown = basePages;
  for (const [name, context] of Object.entries(run.contexts)) {
    const page = await run.newPage(context, `${name}-base`);
    await page.goto(`${run.base}/app/`);
    await run.waitAppReady(page, `${name} base`);
    basePages[name] = page;
  }
  await run.alignWindows(basePages.wide, basePages.narrow, "wide-base", "narrow-base");
  for (const [name, page] of Object.entries(basePages)) {
    const panel = await run.openPanel(page);
    await run.wait(`step 8: the base version shows the complete run history in ${name}`, 15_000, async () => {
      await run.openClosed(page);
      const text = await panel.innerText();
      // Closed rows show the worker identity only when expanded.
      for (const id of [1, 3]) {
        const row = panel.locator(`article[data-task-id="${id}"]`);
        const head = row.locator(".agents-task-title");
        if (await head.getAttribute("aria-expanded") === "false") await head.click();
      }
      if (text.includes("backend") && text.includes("frontend")) return true;
      throw new Error(`panel says ${text.replace(/\s+/g, " ").slice(0, 200)}`);
    });
    check(`step 8: the base version shows both runs, backend and frontend, in ${name}`, true);
  }
  await run.shot("step8-base", basePages);
  await Promise.all(Object.values(basePages).map((page) => page.close()));
  await run.stopApp();
  renameCopy(BASE_ID, testedId);
  await run.startApp({ binary: run.options.binary, web: true, env: copyEnv, root: copyRoot, label: "new-on-copy" });
  const newPages = {};
  run.shown = newPages;
  for (const [name, context] of Object.entries(run.contexts)) {
    const page = await run.newPage(context, `${name}-new-copy`);
    await page.goto(`${run.base}/app/`);
    await run.waitAppReady(page, `${name} new copy`);
    newPages[name] = page;
  }
  // Check the saved setting on Default after both pages select it.
  await run.alignWindows(newPages.wide, newPages.narrow, "wide-new-copy", "narrow-new-copy");
  for (const [name, page] of Object.entries(newPages)) {
    await run.openPanel(page);
    await run.wait(`step 8: going back to the new build finds the tasks in ${name}`, 15_000, async () => {
      await run.openClosed(page);
      const statuses = await Promise.all([1, 2, 3, 4].map((id) => run.status(page, id)));
      if (statuses.join() === "Done,Canceled,Canceled,Needs you") return true;
      throw new Error(`tasks 1 to 4 show ${statuses.join()}; panel says ${(await run.panel(page).innerText()).replace(/\s+/g, " ").slice(0, 200)}`);
    });
    check(`step 8: back on the new build ${name} shows tasks 1 to 4 as before`, true);
  }
  await noNewTask(newPages);

  // Step 9: no page error, no token in any log.
  check("step 9: no page errors in either window", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
  const logs = [];
  for (const file of fs.readdirSync(run.root).filter((name) => name.endsWith(".log"))) {
    logs.push(...fs.readFileSync(path.join(run.root, file), "utf8").split("\n").filter((line) => !/pair=|Pair the first device|pairing code/i.test(line)));
  }
  if (fs.existsSync(run.eventsFile)) logs.push(...fs.readFileSync(run.eventsFile, "utf8").split("\n"));
  const leaked = logs.filter((line) => line.includes(run.code) || /\b(?:token|cookie)\s*[=:]\s*[A-Za-z0-9_-]{16,}/i.test(line) || /\b[0-9a-f]{40,}\b/i.test(line));
  check("step 9: no token in any log", leaked.length === 0, leaked.slice(0, 2).join(" | ").slice(0, 200));
  check("reported files opened before and after restart", !missingResults.length, missingResults.join(", "));
}
