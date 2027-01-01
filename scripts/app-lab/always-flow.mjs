import fs from "node:fs";
import { sleep } from "./agents-tasks-helpers.mjs";
import { workerAction } from "./lab-common.mjs";
// agents-tasks.mjs --case always: a worker that the owner once started by a click
// goes on, gets another task and ends without a card once Always allow is chosen.
// A card that is open at that moment starts too, as soon as there is a place.

export async function alwaysFlow(run, check) {
  const { wide } = run;
  await run.openPanel(wide);
  await run.startFixture(wide, "Codex");
  const mode = (value) => workerAction(wide, { kind: "setApproval", mode: value });
  const cards = async () => {
    const { proposals, stops } = await workerAction(wide, { kind: "list" });
    return [...(proposals ?? []), ...(stops ?? [])];
  };
  const answer = async (label) => {
    run.open(label);
    return (await run.waitEvent(`answer to ${label}`, (e) => e.event === "answer" && e.label === label)).answer;
  };
  const works = (head) => run.waitEvent(`work on ${head}`, (e) => e.event === "task" && e.head === head, 40_000);
  const report = async (head) => {
    run.open(`report-${head}`);
    await run.wait(`report of ${head}`, 20_000, async () => {
      const { runs } = await workerAction(wide, { kind: "list" });
      return runs?.some((r) => r.tabName === "eval" && r.report?.includes(head));
    });
  };

  await mode("ask");
  const first = await answer("first");
  check("Ask first shows a card", first.status === "pending_review", JSON.stringify(first));
  const [card] = await run.wait("the card", 10_000, async () => { const all = await cards(); return all.length ? all : null; });
  check("the card says why it asks", card.why === "Worker approval is set to Ask first.", card.why);
  await sleep(500);
  await run.shot("always-1-why");
  const approved = await run.approveIn(wide);
  check("the owner starts it by a click", !approved.error, approved.error);
  await works("one");
  await report("one");
  const stop = await answer("stop");
  const asked = (await cards()).find((c) => c.runId);
  check("Ask first asks before a stop and says why", stop.status === "pending_confirmation" && asked?.why === card.why, JSON.stringify([stop, asked]));

  await mode("always");
  for (const [label, head] of [["again", "two"], ["other", "three"]]) {
    const next = await answer(label);
    check(`Always allow: ${label} starts without a card`, next.status === "starting" && !(await cards()).length, JSON.stringify(next));
    await works(head);
    await report(head);
  }
  const end = await answer("end");
  check("Always allow: it ends without a card", end.status === "stopped" && !(await cards()).length, JSON.stringify(end));

  await works("full 4");
  await mode("ask");
  const late = await answer("card");
  check("Ask first asks again", late.status === "pending_review" && (await cards()).length === 1, JSON.stringify(late));
  await mode("always");
  await sleep(2000);
  check("with four workers open it waits without a card", !(await cards()).length && !run.events().some((e) => e.event === "task" && e.head === "four"));
  await answer("room");
  await works("four");
  check("it starts by itself once there is a place", !(await cards()).length);
  await run.shot("always-2-no-card");
  const log = fs.readFileSync(run.appLog, "utf8");
  const reasons = [...log.matchAll(/workers: (?:asks first|starts by itself) .*reason=(\w+)/g)].map((m) => m[1]);
  check("the log has the reason of each decision", reasons.join(" ") === "ask_first ask_first always always always always always always ask_first always", reasons.join(" "));
  const errors = run.events().filter((e) => e.event === "error");
  check("no stand-in had an error", errors.length === 0, JSON.stringify(errors));
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
