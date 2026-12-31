import fs from "node:fs";
import path from "node:path";
import { sleep, waitPortFree } from "./agents-tasks-helpers.mjs";
import { workerAction, workerScope } from "./lab-common.mjs";
// agents-tasks.mjs --case switch: the owner asks in the chat for another worker on a
// running task. The old one ends only at a proven safe point or on the owner's word,
// and the new one starts only when the process of the old one is gone.

const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };

/** Both programs of this case, in place of the usual stand-ins. */
export function prepareSwitch(fakebin) {
  for (const name of ["codex", "claude"])
    fs.writeFileSync(path.join(fakebin, name), `#!/bin/sh\nexec /usr/bin/node "$(dirname "$0")/switch.mjs" ${name} "$@"\n`);
}

export async function switchFlow(run, check) {
  const { wide } = run;
  await run.openPanel(wide);
  const workers = () => run.events().filter((e) => e.event === "worker");
  const worker = (label) => run.waitEvent(`worker ${label}`, (e) => e.event === "worker" && e.label === label, 40_000);
  const turns = () => run.events().filter((e) => e.event === "turn");
  const told = (text) => run.waitEvent(`the chat hears: ${text}`, (e) => e.event === "turn" && !e.text.includes("CALL ") && e.text.includes(text), 40_000);
  const gone = (pid) => run.wait(`the end of ${pid}`, 30_000, () => !alive(pid));
  const files = (end) => fs.readdirSync(path.join(run.root, "xdg/data"), { recursive: true })
    .filter((file) => file.endsWith(end)).map((file) => path.join(run.root, "xdg/data", file));
  const switches = () => files("switches.json").flatMap((file) => JSON.parse(fs.readFileSync(file, "utf8")));
  const last = (id) => switches().find((s) => s.id === id);

  const chat = (action) => {
    const { spaceId, activationEpoch } = run.scope;
    return wide.evaluate((request) => window.__TAURI_INTERNALS__.invoke("coordinator_chat", { request }).catch((e) => { throw new Error(JSON.stringify(e)); }), { spaceId, activationEpoch, action });
  };
  // A turn that just ends changes the revision, so it is read again.
  const choose = (model) => run.wait("the choice of the chat", 10_000, async () => {
    const { snapshot: { change } } = await chat({ kind: "snapshot" });
    return chat({ kind: "setChoice", engine: "codex", model, generation: change.generation, revision: change.revision });
  });
  let sent = 0;
  /** One message of the owner, and what the tools answered in its turn. */
  const say = async (...calls) => {
    const text = `Message ${++sent}. CALL ${JSON.stringify(calls)}`;
    const { snapshot } = await chat({ kind: "snapshot" });
    await chat({ kind: "sendMessage", request: crypto.randomUUID(), text, generation: snapshot.change.generation });
    return (await run.waitEvent(`turn ${sent}`, (e) => e.event === "turn" && e.text.includes(`Message ${sent}. `), 60_000)).answers;
  };
  const { runs: none } = await workerAction(wide, { kind: "list" });
  check("it starts without workers", none.length === 0);
  run.scope = workerScope(wide);
  await choose(null);

  const begin = async (label, kind) => {
    const [made] = await say(["task_create", { title: `Task ${label}`, kind: "question", requestId: `t-${label}` }]);
    check(`the task of ${label} is there`, made.task > 0, JSON.stringify(made).slice(0, 300));
    const args = { task: made.task, name: label, provider: "claude", brief: `WORK ${kind} ${label}`, placement: "shared", requestId: `s-${label}` };
    const [started] = await say(["agent_spawn", args]);
    check(`${label} starts`, started.status === "starting", JSON.stringify(started).slice(0, 300));
    return { task: made.task, ...await worker(label) };
  };
  const swap = (old, label, when, requestId) => ["agent_spawn", { task: old.task, name: label, provider: "codex", brief: `WORK next ${label}`, requestId, switch: when }];
  const end = async (label) => {
    const { runs } = await workerAction(wide, { kind: "list" });
    const open = runs.find((r) => r.tabName === label && r.status !== "ended");
    if (open) await workerAction(wide, { kind: "stopRun", runId: open.runId, revision: open.revision });
  };
  /** Nobody of these two wrote after the other one began. */
  const oneWriter = async (old, next) => {
    const read = () => fs.readFileSync(path.join(run.project, "writers.log"), "utf8").trim().split("\n").map((line) => line.split(" "));
    const lines = await run.wait(`ten lines of ${next}`, 10_000, () => {
      const all = read();
      return all.filter(([, label]) => label === next).length > 10 && all;
    });
    const first = lines.findIndex(([, label]) => label === next);
    const late = lines.slice(first).filter(([, label]) => label === old);
    check(`${next} writes only after the last line of ${old}`, first > 0 && late.length === 0, `${late.length} late lines`);
    check(`${next} was started once`, workers().filter((w) => w.label === next).length === 1);
  };

  // A changed preference is no request.
  const idle = await begin("idle", "silent");
  await choose("listed");
  const { switch: _, ...plain } = swap(idle, "idle2", "now", "r-plain")[1];
  const [other] = await say(["agent_spawn", { ...plain, newWorker: true }]);
  await sleep(2_000);
  check("another model of the chat, or a start without a switch, stops nothing", alive(idle.pid) && switches().length === 0, JSON.stringify(other).slice(0, 200));

  // Idle without a report: silence proves nothing, the end of its turn does.
  const [asked, repeated] = await say(swap(idle, "idle3", "safe", "r-idle"), swap(idle, "idle3", "safe", "r-idle"));
  check("the switch is under way, and a repeated call is the same one", asked.status === "switching" && repeated.status === "switching" && switches().length === 1, JSON.stringify([asked, repeated]).slice(0, 500));
  await sleep(4_000);
  check("an idle worker without a report stays", alive(idle.pid) && last("r-idle").phase === "waiting");
  run.open("rest-idle");
  const idle3 = await worker("idle3");
  check("it was gone before the new one started", !alive(idle.pid));
  check("the new one reads what it takes over", /You replace the worker idle\./.test(idle3.brief) && /half done/.test(idle3.brief), idle3.brief.slice(-600));
  await oneWriter("idle", "idle3");
  await run.shot("switch-1-idle");
  await end("idle3");

  // Busy: it goes on until its report.
  const busy = await begin("busy", "busy");
  check("the next turn of the chat knows how the switch ended", turns().some((t) => /in place of idle/.test(t.text + t.context)));
  await say(swap(busy, "busy2", "safe", "r-busy"));
  await sleep(4_000);
  check("a busy worker goes on", alive(busy.pid) && last("r-busy").phase === "waiting");
  run.open("report-busy");
  const busy2 = await worker("busy2");
  check("its report goes to the new one", /Result of busy/.test(busy2.brief) && !alive(busy.pid));
  await oneWriter("busy", "busy2");
  await end("busy2");

  // Tyller dies while it waits, and the page asks again after the restart.
  const crash = await begin("crash", "silent");
  await say(swap(crash, "crash2", "safe", "r-crash"));
  await sleep(4_500); // the workspace file is saved 3 s after a change
  // As a crash: nothing is told to end or saved.
  process.kill(-run.app.pid, "SIGKILL");
  await waitPortFree(run.port);
  const session = `session-${crash.pid}`;
  const saved = () => files("tyller-spaces.json").map((file) => fs.readFileSync(file, "utf8")).join("");
  check("the switch and the conversation of the old agent are on disk", last("r-crash").phase === "waiting" && saved().includes(session));
  await run.startApp({ label: "app-restart" });
  const crash2 = await worker("crash2");
  await gone(crash.pid);
  check("the restart finishes the switch without the page", crash2.at > 0);
  for (const [name, page] of [["wide", wide], ["narrow", run.narrow]]) {
    await page.goto(`${run.base}/app/`);
    await run.waitAppReady(page, name);
  }
  await run.openPanel(wide);
  await workerAction(wide, { kind: "list" });
  run.scope = workerScope(wide);
  const [again] = await say(swap(crash, "crash2", "safe", "r-crash"));
  check("the same call after the restart starts nothing", again.task === crash.task && last("r-crash").phase === "done", JSON.stringify(again).slice(0, 300));
  await sleep(3_000);
  await oneWriter("crash", "crash2");
  check("the old agent was not resumed in its tab", !workers().some((w) => w.brief.includes(session)) && !saved().includes(session));
  await end("crash2");

  // A process that ignores the stop: nobody else starts on its task.
  const stubborn = await begin("stubborn", "stubborn");
  run.children.push({ pid: stubborn.pid }); // a failed run still ends it
  await say(swap(stubborn, "stubborn2", "now", "r-stubborn"));
  await run.waitEvent("the ignored stop", (e) => e.event === "ignored" && e.label === "stubborn");
  await told("still runs");
  check("a failed stop starts nobody", alive(stubborn.pid) && last("r-stubborn").error === "still_running" && !workers().some((w) => w.label === "stubborn2"));
  const [twice, plainly] = await say(swap(stubborn, "stubborn2", "now", "r-stubborn2"), ["agent_spawn", { ...swap(stubborn, "stubborn3", undefined, "r-stubborn3")[1], newWorker: true }]);
  check("nor on a second try or by a plain start", [twice, plainly].every((a) => /worker_still_running/.test(JSON.stringify(a))), JSON.stringify([twice, plainly]).slice(0, 400));
  process.kill(stubborn.pid, "SIGKILL");
  await gone(stubborn.pid);
  const [free] = await say(["agent_spawn", { ...swap(stubborn, "stubborn4", undefined, "r-stubborn4")[1], placement: "shared", newWorker: true }]);
  await worker("stubborn4");
  check("once it is gone the task can go on", free.status === "starting", JSON.stringify(free).slice(0, 200));
  await oneWriter("stubborn", "stubborn4");
  await run.shot("switch-2-end");

  const errors = run.events().filter((e) => e.event === "cli-failed");
  check("no stand-in had an error", errors.length === 0, JSON.stringify(errors.slice(0, 2)));
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
  console.log(`turns ${turns().length}, workers ${workers().map((w) => `${w.label}:${w.pid}`).join(" ")}`);
}
