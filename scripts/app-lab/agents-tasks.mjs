#!/usr/bin/env node
// S6 of the agent tasks plan (#518): the task list end to end, with the
// stand-in agents (scenario "tasks"), a desktop host and two /app windows, one
// 1440 wide and one 390 with touch, on the same Space.
//
//   node scripts/app-lab/agents-tasks.mjs --binary PATH [--web DIR] [--cli PATH]
//        [--base PATH] [--out DIR] [--keep] [--case freebuff|monitor|names|stopped|reuse|approval|approval-cli|approval-space|small|install|groups|groups-walk|groups-walk-phone|switch]
//
// --case freebuff runs only the Freebuff worker: the person copies and pastes.
// --case monitor watches a Freebuff worker and one typed by hand: running,
// quiet and ended, without a byte from Tyller.
// --case reuse gives several tasks to the same workers: one tab, one session.
// --case split lets a worker split its task over two levels; split-real, with
// BRIEF_REAL_CLAUDE, lets one real program do it once.
// --case approval proposes a worker and looks for the question everywhere; approval-cli
// does it with a coordinator that has only the CLI, approval-space with the coordinator
// in a Space a web page made. All over plain HTTP.
// --case small loses an approval request in a restart, deletes a Space with tabs and
// opens a tab in place of a closed one.
// --case install presses Install for missing agents; its npm is a stand-in.
// --case groups starts four workers: one main tab per agent. --case groups-walk (and
// groups-walk-phone) is one sitting of a person, from a Space with old tabs to a reload.
// --case switch replaces the worker of a running task from the chat: idle, busy, over a
// crash of Tyller, and when the old process ignores its stop.
// --case names starts a custom agent by its short name; nobody sees its id.
//
// The host runs as a headless test service on its own free port with a
// temporary HOME and XDG folders; ports 7681 and 8681 are never used and no
// real agent is started. The installed base binary gets a copy of the data
// folder, never the installed folder.

import fs from "node:fs";
import path from "node:path";
import { reuseFlow } from "./reuse-flow.mjs";
import { stoppedFlow } from "./stopped-flow.mjs";
import { approvalFlow } from "./approval-flow.mjs";
import { alwaysFlow } from "./always-flow.mjs";
import { installFlow } from "./install-flow.mjs";
import { groupsFlow } from "./groups-flow.mjs";
import { walkFlow } from "./groups-walk.mjs";
import { smallFlow } from "./small-flow.mjs";
import { switchFlow } from "./switch-flow.mjs";
import { check, note } from "./lab-common.mjs";
import { PLAIN_HOST, TMP, parseArgs } from "./agents-tasks-helpers.mjs";
import { Run } from "./agents-tasks-run.mjs";
import { briefFlow, briefRealFlow } from "./brief-flow.mjs";
import { splitFlow, splitRealFlow } from "./split-flow.mjs";
import { flow } from "./tasks-flow.mjs";
import { freebuffFlow } from "./freebuff-flow.mjs";
import { monitorFlow } from "./monitor-flow.mjs";
import { namesFlow } from "./names-flow.mjs";

const options = parseArgs(process.argv.slice(2));
const run = new Run(options);
console.log(`agents-tasks: binary ${options.binary}`);
console.log(`agents-tasks: cli ${options.cli}`);
console.log(`agents-tasks: web ${options.web}; base ${options.base}`);
try {
  run.prepare();
  await run.startVite();
  await run.startApp();
  if (["freebuff", "approval", "approval-cli", "approval-space"].includes(options.case)) run.base = run.base.replace("127.0.0.1", PLAIN_HOST);
  await run.openWindows();
  await ({ always: alwaysFlow, freebuff: freebuffFlow, monitor: monitorFlow, names: namesFlow, stopped: stoppedFlow, reuse: reuseFlow, brief: briefFlow, "brief-real": briefRealFlow, split: splitFlow, "split-real": splitRealFlow, groups: groupsFlow, "groups-walk": walkFlow, "groups-walk-phone": (...all) => walkFlow(...all, { phone: true }), approval: approvalFlow, install: installFlow, small: smallFlow, switch: switchFlow, "approval-cli": (...all) => approvalFlow(...all, { cli: true }), "approval-space": (...all) => approvalFlow(...all, { own: true }) }[options.case] ?? flow)(run, check);
  console.log("ALL PASS");
} catch (error) {
  console.log(`FAIL case tasks: ${error.message}`);
  try {
    if (run.wide) await run.shot("failure", run.shown ?? run);
  } catch {}
  if (run.pageErrors?.length) console.log(`note page errors: ${run.pageErrors.slice(0, 2).join(" | ")}`);
  if (run.appLog) {
    try {
      const tail = fs.readFileSync(run.appLog, "utf8").split("\n")
        .filter((line) => line && !/pair=|PAIRING|pairing code/i.test(line)).slice(-4).join(" | ");
      if (tail) note(`host log: ${tail.slice(0, 400)}`);
    } catch {}
  }
  process.exitCode = 1;
} finally {
  await run.stop();
  if (!options.keep) try { fs.rmSync(path.join(TMP, `agents-tasks-${process.pid}-copy`), { recursive: true, force: true }); } catch {}
}
