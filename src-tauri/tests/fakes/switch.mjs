// The programs of `agents-tasks.mjs --case switch`. `codex app-server` is the engine
// of the chat: a message of the form CALL <json> makes those tool calls over the real
// bridge, and any other turn only gets an answer. Everything else is a worker that
// writes a line to writers.log of its folder until it ends.

import fs from "node:fs";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { createInterface } from "node:readline";

const [name, ...argv] = process.argv.slice(2);
const LOG = path.join(process.env.HOME, "fake-agents/events.jsonl");
const event = (kind, data = {}) => fs.appendFileSync(LOG, `${JSON.stringify({ at: Date.now(), agent: name, pid: process.pid, event: kind, ...data })}\n`);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Requests over one JSON line each. */
function peer(command) {
  const child = spawn(command, [], { stdio: ["pipe", "pipe", "ignore"] });
  const waiting = new Map();
  let last = 0;
  createInterface({ input: child.stdout }).on("line", (line) => {
    const { id, ...answer } = JSON.parse(line);
    waiting.get(id)?.(answer);
  });
  const send = (message) => child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  return {
    send,
    ask: (method, params) => new Promise((resolve) => {
      waiting.set(++last, resolve);
      send({ id: last, method, params });
    }),
  };
}

async function call(tyller, [tool, args]) {
  const { result, error } = await tyller.ask("tools/call", { name: tool, arguments: args });
  const text = result?.content?.[0]?.text ?? JSON.stringify(error);
  try { return JSON.parse(text); } catch { return text; }
}

async function chat() {
  const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);
  let bridge, context;
  for await (const line of createInterface({ input: process.stdin })) {
    const { id, method, params } = JSON.parse(line);
    if (method === "initialize") send({ id, result: { userAgent: "tyller/0.180.0 (Linux)" } });
    if (method === "model/list") send({ id, result: { data: [{ model: "listed", isDefault: true, hidden: false }] } });
    if (method === "thread/start") {
      context = params.developerInstructions;
      bridge = params.config["mcp_servers.tyller.command"];
      send({ id, result: { thread: { id: "thread" }, model: params.model ?? "listed", instructionSources: [], approvalPolicy: "never", sandbox: { type: "dangerFullAccess" } } });
    }
    if (method !== "turn/start") continue;
    send({ id, result: { turn: { id: "turn" } } });
    const text = params.input[0].text;
    const calls = /CALL (.*)/.exec(text);
    const answers = [];
    if (calls) {
      const tyller = peer(bridge);
      await tyller.ask("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "fake", version: "0" } });
      tyller.send({ method: "notifications/initialized" });
      for (const one of JSON.parse(calls[1])) answers.push(await call(tyller, one));
    }
    event("turn", { text, context, answers });
    send({ method: "item/agentMessage/delta", params: { threadId: "thread", turnId: "turn", itemId: "a", delta: "Looked." } });
    send({ method: "turn/completed", params: { threadId: "thread", turn: { id: "turn", status: "completed" } } });
  }
}

async function worker() {
  const brief = argv.join(" ");
  const [, kind, label] = /WORK (\w+) (\w+)/.exec(brief) ?? [null, "none", "none"];
  const cli = (args, input) => {
    const done = spawnSync(process.env.TYLLER_CLI, args, { input, encoding: "utf8" });
    if (done.status !== 0) event("cli-failed", { args, reason: done.stderr.slice(0, 300) });
  };
  const hook = (kind) => cli(["hook", name, kind], JSON.stringify({ session_id: `session-${process.pid}`, prompt: "x" }));
  if (kind === "stubborn") for (const signal of ["SIGHUP", "SIGTERM"]) process.on(signal, () => event("ignored", { label, signal }));
  event("worker", { kind, label, brief });
  setInterval(() => fs.appendFileSync("writers.log", `${Date.now()} ${label} ${process.pid}\n`), 50);
  // Its terminal is gone, which does not end a program that ignores the signal.
  process.stdout.on("error", () => {});
  hook("SessionStart");
  hook("UserPromptSubmit");
  const go = (step) => path.join(process.env.HOME, "reach-fake", `go-${step}-${label}`);
  for (;;) {
    for (const step of ["report", "rest"]) {
      if (!fs.existsSync(go(step))) continue;
      fs.rmSync(go(step));
      if (step === "report") cli(["task", "report", "--message", `Result of ${label}`, "--state", "done", "--verified", "Looked at it.", "--files", "none"]);
      hook("Stop");
      event(step, { label });
    }
    await sleep(100);
  }
}

if (argv.some((arg) => /^(--version|-v|-V|--help|-h)$/.test(arg))) console.log(`${name}-fake 0.180.0`);
else if (argv[0] === "app-server") await chat();
else if (argv[0] === "-p") process.exit(1); // the question which models it has
else await worker();
