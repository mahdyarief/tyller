import { workerAction } from "./lab-common.mjs";
import { sleep } from "./agents-tasks-helpers.mjs";
// agents-tasks.mjs --case brief: what a worker reads, how it reports, and a
// follow-up on the same task, once through the command line and once through tools.

export async function briefFlow(run, check) {
  const { wide } = run;
  await run.openPanel(wide);
  await run.startFixture(wide, "Codex");
  await workerAction(wide, { kind: "setApproval", mode: "always" });
  run.open("begin");
  const event = (name, head) => run.waitEvent(`${name}: ${head}`, (e) => e.event === name && e.head === head, 40_000);
  const said = async (head, label) =>
    (await run.waitEvent(`${head} ${label}`, (e) => e.event === "said" && e.head === head && e.label === label, 20_000)).text;
  const lacks = await said("lacks", "refused");
  check("a request without doneMeans is refused by name", /incomplete_brief/.test(lacks) && /doneMeans/.test(lacks), lacks.slice(0, 300));
  for (const name of ["shell", "tools"]) {
    const [one, two] = [`${name} first`, `${name} second`];
    const first = await event("task", one);
    const { text } = await event("brief", one);
    for (const part of ["You are a worker in Tyller,", `Your task is: #`, `Your worker name is: ${name}`, "You work in: ", "=== HOW TO REPORT ===", "=== AFTER YOU REPORT DONE ===", "Done means: It was looked at."])
      check(`${name}: the brief has "${part}"`, text.includes(part));
    const refused = await said(one, "refused");
    check(`${name}: a done report without its parts is refused by name`, /incomplete_report/.test(refused) && /verified/.test(refused) && /files/.test(refused), refused.slice(0, 300));
    check(`${name}: progress is taken`, /reported/.test(await said(one, "progress")));
    run.open(`done-${name}-first`);
    const done = await said(one, "done");
    check(`${name}: done says to stay at the prompt`, /stay at the prompt/.test(done), done.slice(0, 300));
    const again = await said(one, "again");
    check(`${name}: the worker finds its brief again`, again.includes(one) && again.includes("HOW TO REPORT"), again.slice(0, 200));
    const read = await run.waitEvent(`${name}: the coordinator read it`, (e) => e.event === "read" && e.label === name, 20_000);
    check(`${name}: the report has its parts and the worker is free`, read.run.report === `Result of ${one}\nChecked: Ran it twice.\nNot checked: not said\nFiles changed: a.txt` && read.run.free === true, JSON.stringify(read.run).slice(0, 400));
    let alive = false;
    try { alive = process.kill(first.pid, 0); } catch {}
    check(`${name}: it stays open after its report`, alive);
    await run.shot(`brief-${name}-1-done`);
    run.open(`follow-${name}`);
    const second = await event("task", two);
    const { text: next } = await event("brief", two);
    check(`${name}: the follow-up goes on in the same conversation`, second.resumed && second.session === first.session && !second.oldAlive, JSON.stringify(second));
    check(`${name}: its brief says so and counts the run`, next.includes("goes on in your earlier conversation") && next.includes("This is run 2 of this task") && !next.includes(one), next.slice(0, 700));
    run.open(`done-${name}-second`);
    await said(two, "done");
    await run.shot(`brief-${name}-2-followup`);
  }
  const errors = run.events().filter((e) => ["hook-failed", "error", "tool-error", "cli-failed"].includes(e.event));
  check("no stand-in had an error", errors.length === 0, JSON.stringify(errors.slice(0, 2)));
}

/** agents-tasks.mjs --case brief-real, with BRIEF_REAL_CLAUDE: one real program does one short task. */
export async function briefRealFlow(run, check) {
  const { wide } = run;
  await run.openPanel(wide);
  await run.startFixture(wide, "Codex");
  await workerAction(wide, { kind: "setApproval", mode: "always" });
  run.open("begin");
  const read = async (what, count) => {
    await run.wait(what, 240_000, async () => run.events().filter((e) => e.event === "read").length >= count);
    return run.events().filter((e) => e.event === "read").at(-1).run;
  };
  await sleep(6_000);
  await run.showWorker(wide, "real").catch(() => {});
  await run.shot("brief-real-0-started");
  // The program asks once whether to trust the project of this run, made a moment ago.
  await run.wait("the keyboard is in the terminal", 10_000, async () => {
    await wide.mouse.click(700, 400);
    await sleep(400);
    return wide.evaluate(() => document.activeElement?.getAttribute("aria-label") === "Terminal input");
  });
  await wide.keyboard.press("ArrowDown");
  await sleep(700);
  await run.shot("brief-real-0-trust");
  await wide.keyboard.press("Enter");
  await sleep(4000);
  // It may ask about rules from outside the project too; "no" is chosen. Else this is an empty line.
  await wide.keyboard.press("Enter");
  await sleep(5000);
  await run.shot("brief-real-0-works");
  const first = await read("the first report", 1);
  console.log(`report 1: ${first.report}`);
  check("the report has its parts and the worker is free", /\nChecked: (?!not said)/.test(first.report) && /\nFiles changed: .*hello\.txt/.test(first.report) && first.free === true, first.report);
  console.log(`progress: ${JSON.stringify([...new Set(run.events().filter((e) => e.event === "progress").map((e) => e.text))])}`);
  check("it reported progress first", run.events().some((e) => e.event === "progress"));
  await run.shot("brief-real-1-done");
  run.open("follow-real");
  run.open("done-real-second");
  const { answer } = await run.waitEvent("the follow-up", (e) => e.event === "answer" && e.label === "real", 20_000);
  check("the follow-up goes on in the same tab and conversation", answer.sameTab === true && answer.conversation === "continues", JSON.stringify(answer));
  await sleep(5000);
  const second = await read("the second report", 2);
  console.log(`report 2: ${second.report}`);
  check("it knew which file it wrote", second.report.includes("hello.txt") && second.report !== first.report, second.report);
  await run.shot("brief-real-2-followup");
}
