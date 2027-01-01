// Scenario "split": a worker splits its task, one of its parts splits again, and
// the last level may not. "rows" and "deep" work through the command line, the
// others through tools. Scenario "split-real" gives the task to the real program.

// The command line puts its answer into "result".
const json = (text) => {
  try {
    const answer = JSON.parse(text);
    return answer.result ?? answer;
  } catch { return {}; }
};

export async function splitCoordinator({ call, event, gate, sleep, real }) {
  const once = async (name, state) => {
    for (let round = 0; round < 3000; round++) {
      const run = await call("agent_status", { name });
      if (run.reportState === state) return run;
      if (["failed", "done"].includes(run.reportState)) break;
      await sleep(200);
    }
    event("error", { reason: `${name} was never ${state}` });
    return {};
  };
  await gate("begin", 240_000);
  const brief = real
    ? "Two files are needed in the folder parts of this Space: parts/red.txt with the single word red, and parts/blue.txt with the single word blue. This is a check of how work is split, so do not write either file yourself: start one worker for each file, at the same time, each with placement shared. Then read both files."
    : "lead first";
  const { task } = await call("task_create", { title: "Export the report", requestId: "sp-task" });
  await call("agent_spawn", { name: "lead", provider: "claude", task, brief, placement: real ? "shared" : undefined, doneMeans: real ? "Both files hold their one word, each written by its own worker." : undefined, requestId: "sp-1" });
  await gate("look", 240_000);
  event("seen", { agents: await call("agent_list", {}), tasks: await call("task_list", {}) });
  const run = await once("lead", "done");
  event("read", { label: "lead", run, tasks: await call("task_list", {}) });
  await gate("again", 240_000);
  event("answer", { label: "again", answer: await call("agent_assign", { name: "lead", task, brief: "lead second", requestId: "sp-2" }) });
  // Its worker ends without a result, so it gets the task again.
  const again = async (label, brief) => {
    const lead = await call("agent_status", { name: "lead" });
    event("answer", { label, status: lead.status, answer: await call("agent_assign", { name: "lead", task, brief, requestId: `sp-${label}` }) });
  };
  await gate("wake", 240_000);
  await again("wake", "lead third");
  await gate("restart", 400_000);
  await again("restart", "lead fourth");
  await sleep(300_000);
}

// Scenario "always": the owner starts a worker by a click, then allows everything.
export async function alwaysCoordinator({ call, event, gate, sleep }) {
  const step = async (name, op, args) => {
    await gate(name, 240_000);
    event("answer", { label: name, answer: await call(op, args) });
  };
  const { task } = await call("task_create", { title: "Evaluate the page", requestId: "al-task" });
  await step("first", "agent_spawn", { name: "eval", provider: "claude", task, brief: "one", placement: "shared", requestId: "al-1" });
  await step("stop", "agent_stop", { name: "eval", requestId: "al-5" });
  await step("again", "agent_assign", { name: "eval", task, brief: "two", requestId: "al-2" });
  await step("other", "agent_assign", { name: "eval", brief: "three", title: "Fix the page", placement: "shared", requestId: "al-3" });
  await step("end", "agent_stop", { name: "eval", requestId: "al-4" });
  for (const n of [1, 2, 3, 4])
    await call("agent_spawn", { name: `full${n}`, provider: "claude", brief: `full ${n}`, title: `Full ${n}`, placement: "shared", newWorker: true, requestId: `al-full-${n}` });
  await step("card", "agent_spawn", { name: "late", provider: "opencode", brief: "four", title: "Late work", placement: "shared", requestId: "al-6" });
  await step("room", "agent_stop", { name: "full1", requestId: "al-7" });
  await sleep(300_000);
}

export async function splitWorker({ call, event, gate, sleep, head, brief, hook }) {
  event("brief", { head, text: brief });
  const say = async (label, op, args) => {
    const text = await call(op, args);
    event("said", { head, label, text });
    return text;
  };
  const spawn = (name, provider, more = {}) => say(`start ${name}`, "agent_spawn", {
    name, provider, title: `Part ${name}`, brief: name, doneMeans: `${name} is ready.`, requestId: "same-id", placement: "shared", ...more,
  });
  const parts = async () => {
    const found = json(await call("agent_list", {}));
    return Array.isArray(found) ? found : [];
  };
  // Until each of these parts is done; answers what they ask on the way.
  const settle = async (names) => {
    for (let round = 0; round < 1500; round++) {
      const runs = await parts();
      for (const run of runs.filter((r) => r.status === "question"))
        await say("answered", "task_send", { id: run.runId, requestId: `answer-${run.runId}`, questionRevision: run.revision, message: "All columns" });
      if (names.every((name) => runs.some((r) => r.name === name && r.reportState === "done"))) return runs;
      await sleep(200);
    }
    event("error", { reason: `${names} never ended` });
    return [];
  };
  const close = async (names) => {
    for (const run of (await parts()).filter((r) => names.includes(r.name)))
      await say(`closed ${run.name}`, "task_complete", { name: run.name, revision: run.revision });
  };
  const done = (label = "done") => say(label, "task_report", { message: `Result of ${head}`, state: "done", verified: "Read it twice.", files: "none" });

  if (head === "lead first") {
    await spawn("rows", "opencode");
    await done("refused");
    await gate("ask", 240_000);
    await spawn("header", "claude", { requestId: "second-id" });
    await gate("fifth", 240_000);
    await spawn("fifth", "claude", { requestId: "third-id", newWorker: true });
    await say("foreign", "agent_spawn", { name: "x", provider: "claude", brief: "x", doneMeans: "x", task: 1, requestId: "fourth-id" });
    await settle(["rows", "header"]);
    await say("inbox", "task_inbox", {});
    await say("tasks", "task_list", {});
    await gate("close", 240_000);
    await close(["rows", "header"]);
    await done();
  } else if (head === "rows") {
    await spawn("deep", "opencode");
    await settle(["deep"]);
    await done("refused");
    await close(["deep"]);
    await done();
  } else if (head === "deep") {
    await spawn("deeper", "opencode");
    await gate("deep", 240_000);
    await done();
  } else if (head === "header") {
    await say("asked", "task_report", { message: "Which columns?", state: "question", recipient: "coordinator" });
    for (let round = 0; round < 600; round++) {
      const text = await call("task_inbox", {});
      if (text.includes("All columns")) break;
      await sleep(200);
    }
    await done();
  } else if (head === "lead second") {
    await say("reused", "agent_assign", { name: "rows", title: "Part again", brief: "rows stays", doneMeans: "It stays.", requestId: "fifth-id" });
  }
  if (head === "lead third") {
    // It ends its turn too early, and once more after it was woken.
    let screen = "";
    process.stdin.on("data", (chunk) => {
      screen += chunk;
      if (!screen.endsWith("\r")) return;
      event("woken", { head, text: screen.replace(/\x1b\[20[01]~/g, "") });
      screen = "";
      hook("UserPromptSubmit");
      setTimeout(() => hook("Stop"), 1_000);
    });
    process.stdout.write("\x1b[?2004h> ");
    await spawn("solo", "opencode", { newWorker: true, requestId: "sixth-id" });
  } else if (head === "solo") {
    await gate("solo", 240_000);
    await done();
  } else if (head === "lead fourth") {
    await say("start open", "agent_assign", { name: "solo", brief: "open", doneMeans: "It is ready.", requestId: "seventh-id" });
  }
  hook("Stop");
  await sleep(600_000);
}
