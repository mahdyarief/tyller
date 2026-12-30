// Stand-in for the real agents (codex, claude, agy), driven by
// src-tauri/tests/fakes/{codex,claude,agy}. It behaves like the real ones under
// the three conditions of agent-reach-plan.md section 8:
//   A  the login shell's PATH puts another `tyller` first (wrong-tyller)
//   B  connect() is refused for the agent's own shell commands (noconnect.py)
//   C  codex hands commands and MCP to a shared daemon (foreign-daemon) unless
//      argv excludes it with a non-feature `-c` or `--no-daemon`
// Switches are the env vars REACH_FAKE_A/B/C (or files in $HOME/reach-fake/a,
// b, c); REACH_FAKE_SCENARIO is "two" (default), "one" or "tasks" (the task
// list end to end: tasks, a question answered in its terminal, a done worker
// completed by the coordinator, a person's cancel seen by the wait, a second
// worker stopped with its task). REACH_FAKE_SILENT
// starts without contacting Tyller and REACH_FAKE_EXIT exits at once.
// No token value is ever written to stdout, stderr or the event log.

import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { alwaysCoordinator, splitCoordinator, splitWorker } from "./split.mjs";

const NAME = process.env.REACH_FAKE_NAME || path.basename(process.argv[1]);
const ARGV = process.argv.slice(2);
const HOME = process.env.HOME || "";
const HERE = import.meta.dirname;
const LOG_DIR = path.join(HOME, "fake-agents");
// The task of a worker stands last in its brief, after this line.
const TASK_START = "=== TASK ===\n";
fs.mkdirSync(LOG_DIR, { recursive: true });

const secrets = [process.env.TYLLER_CONTROL_TOKEN, process.env.REACH_FOREIGN_TOKEN].filter((v) => typeof v === "string" && v.length >= 4);
export const safe = (value) => {
  let text = String(value ?? "");
  for (const secret of secrets) text = text.split(secret).join("<redacted>");
  return text;
};
function event(name, data = {}) {
  const record = { at: Date.now(), agent: NAME, pane: process.env.TYLLER_PANE_ID ?? null, event: name, ...data };
  const line = safe(JSON.stringify(record)) + "\n";
  fs.appendFileSync(path.join(LOG_DIR, "events.jsonl"), line);
  try {
    const extra = record.reason ? `: ${safe(record.reason).slice(0, 160)}` : "";
    process.stderr.write(`[fake-${NAME}] ${name}${extra}\n`);
  } catch {}
}
function switched(name) {
  const env = process.env[`REACH_FAKE_${name.toUpperCase()}`];
  if (env !== undefined) return !["", "0", "false", "no"].includes(env.toLowerCase());
  return fs.existsSync(path.join(HOME, "reach-fake", name.toLowerCase()));
}
function scenario() {
  if (process.env.REACH_FAKE_SCENARIO) return process.env.REACH_FAKE_SCENARIO.trim();
  try {
    return fs.readFileSync(path.join(HOME, "reach-fake", "scenario"), "utf8").trim() || "two";
  } catch {
    return "two";
  }
}
// What Tyller refuses a request or a done report without. `null` leaves it out.
function whole(op, args) {
  const needs = /^agent_(spawn|assign)$/.test(op) ? { doneMeans: "It was looked at." }
    : op === "task_report" && args.state === "done" ? { verified: "Looked at it.", files: "none" } : {};
  return Object.fromEntries(Object.entries({ ...needs, ...args }).filter(([, value]) => value !== null));
}
const DONE_FLAGS = "--verified 'Looked at it.' --files none";
const shq = (value) => `'${String(value).replaceAll("'", `'\\''`)}'`;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
function usage(message) {
  process.stderr.write(`${NAME}: ${message}\n`);
  process.exit(2);
}
function helpVersion(name) {
  process.stdout.write(`${name}-fake 0.0.0\n`);
  process.exit(0);
}

// What Tyller adds so that the program asks nothing itself.
const FULL_ACCESS = NAME === "codex" ? "--dangerously-bypass-approvals-and-sandbox"
  : ["opencode", "kilo"].includes(NAME) ? "--auto" : "--dangerously-skip-permissions";

function parseCodex(argv) {
  const p = { c: [], model: null, resume: false, positionals: [], noDaemon: false, remote: false, cloud: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (["--version", "-V", "-v", "--help", "-h"].includes(arg)) helpVersion("codex");
    if (arg === "--no-daemon") { p.noDaemon = true; continue; }
    if (arg === "--remote") { p.remote = true; continue; }
    if (arg === "--cloud") { p.cloud = true; continue; }
    if (arg === FULL_ACCESS) continue;
    if (arg === "--model") {
      if (i + 1 >= argv.length) usage("--model needs a value");
      p.model = argv[++i];
      continue;
    }
    if (arg.startsWith("--model=")) { p.model = arg.slice("--model=".length); continue; }
    if (arg === "-c") {
      if (i + 1 >= argv.length) usage("-c needs a value");
      p.c.push(argv[++i]);
      continue;
    }
    if (arg.startsWith("-c=")) { p.c.push(arg.slice(3)); continue; }
    if (arg === "resume") { p.resume = true; continue; }
    if (arg === "--") { p.positionals.push(...argv.slice(i + 1)); break; }
    if (arg.startsWith("-")) usage(`unknown flag ${arg}`);
    p.positionals.push(arg);
  }
  p.brief = p.positionals.length ? p.positionals[p.positionals.length - 1] : "";
  if (p.resume && p.positionals.length >= 2) p.sessionId = p.positionals[p.positionals.length - 2];
  return p;
}

const CLAUDE_VALUE = new Set([
  "--mcp-config", "--allowedTools", "--allowed-tools", "--model", "--resume", "--permission-mode",
  "--output-format", "--max-turns", "--fallback-model", "--settings", "--setting-sources", "--add-dir",
  "--append-system-prompt", "--system-prompt", "--tools", "--disallowedTools", "--disallowed-tools",
  "--session-id", "--continue", "--working-directory",
]);
const CLAUDE_BOOL = new Set([
  "--dangerously-skip-permissions", "--allow-dangerously-skip-permissions", "--print", "-p", "--verbose",
  "--debug", "--replay-user-messages", "--no-session-persistence", "--include-partial-messages",
  "--continue",
]);
function parseClaude(argv) {
  const p = { mcpConfigs: [], allowedTools: [], model: null, resume: null, positionals: [] };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (["--version", "-V", "-v", "--help", "-h"].includes(arg)) helpVersion("claude");
    if (CLAUDE_BOOL.has(arg)) continue;
    const eq = arg.indexOf("=");
    const flag = arg.startsWith("--") && eq > 0 ? arg.slice(0, eq) : arg;
    if (CLAUDE_VALUE.has(flag)) {
      const value = arg.startsWith("--") && eq > 0 ? arg.slice(eq + 1) : argv[++i];
      if (value === undefined) usage(`${flag} needs a value`);
      if (flag === "--mcp-config") p.mcpConfigs.push(value);
      else if (flag === "--allowedTools" || flag === "--allowed-tools") p.allowedTools.push(...value.split(",").map((t) => t.trim()).filter(Boolean));
      else if (flag === "--model") p.model = value;
      else if (flag === "--resume") p.resume = value;
      continue;
    }
    if (arg.startsWith("-")) usage(`unknown flag ${arg}`);
    p.positionals.push(arg);
  }
  p.brief = p.positionals.length ? p.positionals[p.positionals.length - 1] : "";
  return p;
}

function parseAgy(argv) {
  const p = { model: null, prompt: null, positionals: [], noServer: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (["--version", "-V", "-v", "--help", "-h"].includes(arg)) helpVersion("agy");
    if (arg === "--no-server") { p.noServer = true; continue; }
    if (arg === FULL_ACCESS) continue;
    if (arg === "--prompt-interactive" || arg === "-i") {
      if (i + 1 >= argv.length) usage(`${arg} needs a value`);
      p.prompt = argv[++i];
      continue;
    }
    if (arg.startsWith("--prompt-interactive=")) { p.prompt = arg.slice("--prompt-interactive=".length); continue; }
    if (arg === "--model") {
      if (i + 1 >= argv.length) usage("--model needs a value");
      p.model = argv[++i];
      continue;
    }
    if (arg.startsWith("--model=")) { p.model = arg.slice("--model=".length); continue; }
    if (arg.startsWith("-")) usage(`unknown flag ${arg}`);
    p.positionals.push(arg);
  }
  p.brief = p.prompt ?? p.positionals[p.positionals.length - 1] ?? "";
  return p;
}

function parseOpencode(argv) {
  const p = { prompt: "", resume: null };
  for (let i = 0; i < argv.length; i++) {
    if (["--version", "-V", "-v", "--help", "-h"].includes(argv[i])) helpVersion(NAME);
    if (argv[i] === FULL_ACCESS) continue;
    if (argv[i] === "--prompt") p.prompt = argv[++i] ?? usage("--prompt needs a value");
    else if (argv[i] === "--session") p.resume = argv[++i] ?? usage("--session needs a value");
    else usage(`unknown argument ${argv[i]}`);
  }
  p.brief = p.prompt;
  return p;
}

// Codex `config_exclusion`: only plain boolean features.* and two display keys
// keep the shared daemon. Anything else, including our tyller_pane server, makes
// codex run the session itself.
function codexExcludesShared(p) {
  if (p.noDaemon) return true;
  const booleanFeature = /^features\.[A-Za-z0-9_.-]+\s*=\s*(true|false)$/;
  const display = new Set(["hide_agent_reasoning", "model_verbosity"]);
  return p.c.some((value) => {
    const text = value.trim();
    if (booleanFeature.test(text)) return false;
    return !display.has(text.split("=")[0].trim());
  });
}

function codexServer(p) {
  for (const value of p.c) {
    const prefix = "mcp_servers.tyller_pane=";
    if (!value.startsWith(prefix)) continue;
    const rest = value.slice(prefix.length);
    const cmd = rest.match(/command=("(?:\\.|[^"\\])*")/);
    const args = rest.match(/args=(\[[^\]]*\])/);
    const env = rest.match(/env_vars=(\[[^\]]*\])/);
    if (!cmd) continue;
    try {
      return {
        command: JSON.parse(cmd[1]),
        args: args ? JSON.parse(args[1]) : ["mcp"],
        envVars: env ? JSON.parse(env[1]) : [],
      };
    } catch {}
  }
  return null;
}

function claudeServer(p) {
  for (const raw of p.mcpConfigs) {
    try {
      const parsed = JSON.parse(raw);
      const server = parsed?.mcpServers?.tyller_pane;
      if (server?.command) return { command: server.command, args: server.args ?? ["mcp"], envVars: [] };
    } catch {}
  }
  return null;
}

function decoder() {
  const p = NAME === "codex" ? parseCodex(ARGV) : NAME === "claude" ? parseClaude(ARGV) : ["opencode", "kilo"].includes(NAME) ? parseOpencode(ARGV) : parseAgy(ARGV);
  const server = NAME === "codex" ? codexServer(p) : NAME === "claude" ? claudeServer(p) : null;
  return { p, server };
}

const { p, server } = decoder();
const brief = p.brief || "";
const role = /You coordinate CLI workers/.test(brief) ? "coordinator" : "worker";
const ownTask = brief.slice(brief.includes(TASK_START) ? brief.indexOf(TASK_START) + TASK_START.length : 0);
const taskHead = ownTask.split("\n").map((line) => line.trim()).find(Boolean) ?? "task";

function reportHead() {
  const first = taskHead;
  return first.length > 120 ? `${first.slice(0, 117)}...` : first;
}

if (switched("exit")) {
  event("exit-at-once", { role });
  process.stderr.write(`[fake-${NAME}] exiting at once\n`);
  process.exit(1);
}
if (switched("silent")) {
  event("silent", { role, reason: "starts without contacting Tyller" });
  await sleep(150_000);
  process.exit(0);
}

// --- condition C: codex's shared background process -------------------------
function foreignInfo() {
  let addr = process.env.REACH_FOREIGN_ADDR;
  let token = process.env.REACH_FOREIGN_TOKEN ?? "";
  let pane = process.env.REACH_FOREIGN_PANE ?? "";
  if (!addr) {
    try {
      const saved = JSON.parse(fs.readFileSync(path.join(HOME, "reach-fake", "foreign.json"), "utf8"));
      addr = saved.addr;
      token = saved.token ?? "";
      pane = saved.pane ?? "";
    } catch {}
  }
  return { addr: addr || "127.0.0.1:0", token: String(token), pane: String(pane) };
}

async function foreignHandoff() {
  const { addr, token, pane } = foreignInfo();
  event("foreign-handoff", { role, addr });
  await new Promise((resolve) => {
    const [host, portText] = addr.split(":");
    const socket = net.connect({ host, port: Number(portText) });
    const done = () => { try { socket.end(); } catch {} resolve(); };
    socket.setTimeout(1000, done);
    socket.on("connect", () => {
      socket.write(`${JSON.stringify({ kind: role, agent: NAME, token, pane, argv: ARGV.map((a) => a.slice(0, 200)) })}\n`);
      setTimeout(done, 200);
    });
    socket.on("error", done);
  });
  process.exit(1);
}

const foreignMode = NAME === "codex" && switched("c") && !codexExcludesShared(p);
event("started", {
  role,
  mode: foreignMode ? "foreign" : server ? "mcp" : "cli",
  model: p.model ?? null,
  hasServer: !!server,
  fullAccess: ARGV.includes(FULL_ACCESS),
  denyCircuit: { a: switched("a"), b: switched("b"), c: switched("c") },
  task: role === "worker" ? reportHead() : null,
});
if (foreignMode) await foreignHandoff();

// --- shell commands (the agent's own commands; condition B applies here) ----
function shellRun(command) {
  const args = ["-lc", command];
  const result = switched("b")
    ? spawnSync("python3", [path.join(HERE, "noconnect.py"), "bash", ...args], { encoding: "utf8", timeout: 25_000, cwd: process.cwd() })
    : spawnSync("bash", args, { encoding: "utf8", timeout: 25_000, cwd: process.cwd() });
  return { code: result.status ?? 1, out: result.stdout ?? "", err: result.stderr ?? "", signal: result.signal ?? null };
}

function parseCli(stdout, stderr) {
  for (const raw of [stdout, stderr]) {
    const text = raw.trim();
    if (!text) continue;
    const lines = text.split("\n").filter((line) => line.trim());
    for (const line of lines.reverse()) {
      try {
        const value = JSON.parse(line);
        if (value && typeof value === "object" && ("ok" in value || "result" in value || "error" in value)) return value;
      } catch {}
    }
  }
  return null;
}

function runCli(command, label) {
  const result = shellRun(command);
  const parsed = parseCli(result.out, result.err);
  if (!parsed || parsed.ok === false || result.code !== 0) {
    event("cli-failed", {
      role,
      label,
      command: command.slice(0, 400),
      code: result.code,
      out: safe(result.out).slice(0, 300),
      err: safe(result.err).slice(0, 600),
    });
    process.exit(1);
  }
  return parsed;
}

// The CLI a text names: in its first whole command, or as the way without the tools.
function programFrom(text) {
  const match = /run the program (.+?) with (?:agent spawn|task report)/.exec(text) ?? /`("(?:[^"\\]|\\.)*"|\S+) task (?:create|report) /.exec(text);
  return match ? decodeProgram(match[1]) : null;
}
function decodeProgram(raw) {
  const text = raw.trim();
  if (text.startsWith('"')) {
    try { return shq(JSON.parse(text)); } catch {}
  }
  return text.split(/\s+/)[0];
}

// --- MCP over stdio ---------------------------------------------------------
function mcpEnvironment(envVars) {
  if (NAME !== "codex") return { ...process.env };
  const env = {};
  for (const key of ["HOME", "PATH", "SHELL", "USER", "TERM", "LOGNAME"]) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  for (const name of envVars ?? []) {
    if (typeof name === "string" && process.env[name] !== undefined) env[name] = process.env[name];
  }
  return env;
}

async function mcpSession(cfg) {
  const child = spawn(cfg.command, cfg.args.length ? cfg.args : ["mcp"], {
    stdio: ["pipe", "pipe", "pipe"],
    env: mcpEnvironment(cfg.envVars),
  });
  let buffer = "";
  let stderr = "";
  let nextId = 1;
  const pending = new Map();
  const failAll = (error) => {
    for (const { reject } of pending.values()) reject(error);
    pending.clear();
  };
  child.stdout.on("data", (chunk) => {
    buffer += chunk.toString("utf8");
    for (;;) {
      const at = buffer.indexOf("\n");
      if (at < 0) break;
      const line = buffer.slice(0, at).trim();
      buffer = buffer.slice(at + 1);
      if (!line) continue;
      let message;
      try { message = JSON.parse(line); } catch { continue; }
      if (message.id !== undefined && pending.has(message.id)) {
        const waiter = pending.get(message.id);
        pending.delete(message.id);
        clearTimeout(waiter.timer);
        waiter.resolve(message);
      }
    }
  });
  child.on("error", (error) => { stderr += `\nspawn: ${error.message}`; failAll(error); });
  child.on("exit", (code, signal) => failAll(new Error(`mcp server exited ${code ?? signal}: ${stderr.slice(-300)}`)));
  child.stderr.on("data", (chunk) => { stderr += chunk.toString("utf8"); if (stderr.length > 4000) stderr = stderr.slice(-4000); });
  const send = (message) => child.stdin.write(`${JSON.stringify(message)}\n`);
  const request = (method, params, timeoutMs = 8000) => new Promise((resolve, reject) => {
    const id = nextId++;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error(`${method} timed out after ${timeoutMs} ms`));
    }, timeoutMs);
    pending.set(id, { resolve, reject, timer });
    send({ jsonrpc: "2.0", id, method, params });
  });
  const notify = (method, params) => send({ jsonrpc: "2.0", method, ...(params ? { params } : {}) });
  await request("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: `fake-${NAME}`, version: "0.0.0" } });
  notify("notifications/initialized");
  const listed = await request("tools/list", {});
  if (listed.error) throw new Error(`tools/list: ${listed.error.message}`);
  const tools = listed.result?.tools ?? [];
  const callTool = async (name, given, timeoutMs = 8000) => {
    const args = whole(name, given);
    const response = await request("tools/call", { name, arguments: args }, timeoutMs);
    if (response.error) return { ok: false, text: `${response.error.code}: ${response.error.message}`, json: null };
    const result = response.result ?? {};
    const text = (result.content ?? []).filter((part) => part.type === "text").map((part) => part.text).join("");
    let json = null;
    try { json = JSON.parse(text); } catch {}
    return { ok: !result.isError, text, json };
  };
  const close = () => { try { child.stdin.end(); child.kill(); } catch {} };
  return { tools, callTool, close };
}

function toolAnnotations(tools, name) {
  const tool = tools.find((entry) => entry.name === name);
  return tool?.annotations;
}
function codexWouldAsk(annotations) {
  const a = annotations ?? {};
  if (a.readOnlyHint === true || a.readOnly_hint === true) return false;
  const destructive = a.destructiveHint ?? a.destructive_hint;
  const openWorld = a.openWorldHint ?? a.open_world_hint;
  if (destructive === false && openWorld === false) return false;
  return true;
}
function promptRequired(tool, annotations, why) {
  const data = { role, tool, annotations: annotations ?? null, why };
  event("prompt_required", data);
  fs.writeFileSync(path.join(LOG_DIR, `prompt-${tool}-${process.pid}.json`), safe(JSON.stringify(data)));
  process.stderr.write(`[fake-${NAME}] prompt marker: the agent would ask before ${tool}\n`);
  process.exit(3);
}
function checkToolPolicy(tools, names) {
  for (const name of names) {
    const tool = tools.find((entry) => entry.name === name);
    if (!tool) {
      event("error", { role, reason: `tool ${name} is not listed` });
      process.exit(1);
    }
    if (NAME === "codex") {
      const annotations = toolAnnotations(tools, name);
      if (codexWouldAsk(annotations)) promptRequired(name, annotations, "codex asks unless read-only or not destructive and closed-world");
    }
  }
}
function checkClaudeAllowed(allowed, names) {
  for (const name of names) {
    const full = `mcp__tyller_pane__${name}`;
    if (!allowed.includes(full)) promptRequired(name, null, `claude allowedTools lacks ${full}`);
  }
}

const STOP_TEXT = "Use a semicolon delimiter.";

function pollInbox(session, timeoutMs) {
  return new Promise((resolve) => {
    const deadline = Date.now() + timeoutMs;
    const step = async () => {
      const inbox = await session.callTool("task_inbox", {}).catch(() => ({ ok: false }));
      if (inbox.ok && Array.isArray(inbox.json) && inbox.json.length > 0) return resolve(inbox.json);
      if (Date.now() > deadline) return resolve(null);
      setTimeout(step, 500);
    };
    void step();
  });
}

// Holds the scenario until the test saw a short-lived state in both windows
// and wrote this gate; without a test it goes on after a while.
async function gate(name, ms = 45_000) {
  const file = path.join(HOME, "reach-fake", `go-${name}`);
  const end = Date.now() + ms;
  while (!fs.existsSync(file) && Date.now() < end) await sleep(100);
}

async function tasksCoordinator(session) {
  checkToolPolicy(session.tools, [
    "agent_spawn", "agent_wait", "task_create", "task_update", "task_list", "task_complete",
  ]);
  if (NAME === "claude") {
    checkClaudeAllowed(p.allowedTools, ["agent_spawn", "agent_wait", "task_create", "task_update", "task_list", "task_complete"]);
  }
  const tool = async (name, args, timeoutMs = 15_000) => {
    const response = await session.callTool(name, args, timeoutMs);
    return response;
  };
  const alive = (parse) => {
    if (!parse.ok) {
      event("tool-error", { role, tool: "task_create", reason: safe(parse.text).slice(0, 300) });
      session.close();
      process.exit(1);
    }
  };

  // Step 1 and step 6: two tasks, with tags and a link as plain text; control
  // and direction characters refused.
  const first = await tool("task_create", {
    title: "Fix <b>CSV</b> import",
    note: "See https://example.test/csv and <b>bold</b>",
    requestId: "tasks-1",
  });
  alive(first);
  event("created", { role, id: first.json?.task, title: "Fix <b>CSV</b> import" });
  const second = await tool("task_create", { title: "Add tests.", requestId: "tasks-2" });
  alive(second);
  event("created", { role, id: second.json?.task, title: "Add tests." });
  const t1 = first.json?.task;
  const t2 = second.json?.task;
  const refused = [
    ["task_create", { title: "Bad \u202E title", requestId: "tasks-bad-1" }],
    ["task_create", { title: "Bad note", note: "note \u200E text", requestId: "tasks-bad-2" }],
    ["task_update", { task: t1, revision: 1, note: "note \u2066 text" }],
  ];
  for (const [name, args] of refused) {
    const response = await tool(name, args);
    if (response.ok) event("refused-missed", { role, tool: name });
    else event("refused", { role, tool: name, reason: safe(response.text).slice(0, 200) });
  }

  // Give both windows time to show the planned tasks before a proposal.
  await sleep(3000);
  // Step 2: propose one worker for task 1.
  const spawn1 = await tool("agent_spawn", {
    name: "backend", provider: "claude", title: "Fix CSV import", brief: "Fix the import.",
    requestId: "tasks-spawn-1", task: t1,
  });
  if (!spawn1.ok) {
    event("tool-error", { role, tool: "agent_spawn", name: "backend", reason: safe(spawn1.text).slice(0, 300) });
    session.close();
    process.exit(1);
  }
  event("proposed", { role, name: "backend", provider: "claude", status: spawn1.json?.status ?? null });

  let since;
  let answered = false;
  let completed = false;
  let answeredCancel = false;
  let spawnedSecond = false;
  let secondTask = null;
  let ready = false;
  const agents = new Map();
  const changedTasks = new Map();
  for (let round = 0; round < 140; round++) {
    const args = { seconds: 10 };
    if (since) args.since = since;
    const response = await tool("agent_wait", args, 25_000);
    if (!response.ok) {
      event("tool-error", { role, tool: "agent_wait", reason: safe(response.text).slice(0, 300) });
      session.close();
      process.exit(1);
    }
    const data = response.json ?? {};
    if (data.cursor) since = data.cursor;
    for (const agent of data.agents ?? []) agents.set(agent.runId ?? agent.name, agent);
    for (const task of data.tasks ?? []) changedTasks.set(task.id, task);
    event("wait-return", {
      role,
      changed: data.changed ?? null,
      seen: [...agents.values()].map((a) => ({ name: a.name, status: a.status, report: a.report ?? null })),
      changedTasks: [...changedTasks.values()].map((t) => ({ id: t.id, status: t.status, revision: t.revision })),
    });
    const backend = [...agents.values()].find((a) => a.name === "backend");
    if (backend && backend.status === "question" && !answered) {
      event("question-seen", { role, name: "backend", report: backend.report });
      await gate("answer");
      const sent = await tool("task_send", {
        id: backend.runId, requestId: "tasks-answer-1", message: STOP_TEXT,
      });
      if (sent.ok) {
        answered = true;
        event("answered", { role, name: "backend", report: backend.report });
      } else {
        event("answer-refused", { role, reason: safe(sent.text).slice(0, 200) });
      }
    }
    if (backend && backend.report === "CSV import fixed." && !completed) {
      await gate("complete");
      const response2 = await tool("task_complete", { name: "backend", revision: backend.revision });
      if (response2.ok) {
        completed = true;
        event("completed", { role, name: "backend", task: t1 });
      } else {
        event("complete-refused", { role, reason: safe(response2.text).slice(0, 200) });
      }
    }
    // Step 4: the person canceled task 2; the wait woke with it; an agent
    // update on the closed task is refused.
    if (completed && !answeredCancel && changedTasks.has(t2)) {
      const canceled = changedTasks.get(t2);
      if (canceled.status === "canceled") {
        answeredCancel = true;
        const attempt = await tool("task_update", { task: t2, revision: canceled.revision, status: "waiting" });
        event("update-after-cancel", {
          role, task: t2, ok: attempt.ok, reason: attempt.ok ? null : safe(attempt.text).slice(0, 120),
        });
      }
    }
    // Step 5: a second worker runs; its task is canceled by the person.
    if (answeredCancel && !spawnedSecond) {
      spawnedSecond = true;
      const third = await tool("task_create", { title: "Build the front end", requestId: "tasks-3" });
      alive(third);
      secondTask = third.json?.task;
      event("created", { role, id: secondTask, title: "Build the front end" });
      const spawn2 = await tool("agent_spawn", {
        name: "frontend", provider: "claude", title: "Build the front end", brief: "Build the front end.",
        requestId: "tasks-spawn-2", task: third.json?.task,
        newWorker: true, // backend is free by now
      });
      if (!spawn2.ok) {
        event("tool-error", { role, tool: "agent_spawn", name: "frontend", reason: safe(spawn2.text).slice(0, 300) });
        session.close();
        process.exit(1);
      }
      event("proposed", { role, name: "frontend", provider: "claude", status: spawn2.json?.status ?? null });
    }
    if (spawnedSecond && !ready && [...changedTasks.values()].some((t) => t.title === "Build the front end" && t.status === "canceled")) {
      ready = true;
      // Step 7 needs a running task when the service restarts.
      const fourth = await tool("task_create", { title: "Write the docs", requestId: "tasks-4" });
      alive(fourth);
      const updated = await tool("task_update", { task: fourth.json?.task, revision: 1, status: "in_progress" });
      event("ready-for-restart", { role, task: fourth.json?.task, ok: updated.ok, reason: updated.ok ? null : safe(updated.text).slice(0, 120) });
      fs.writeFileSync(path.join(LOG_DIR, "ready-for-restart.json"), safe(JSON.stringify({
        tasks: [t1, t2, secondTask, fourth.json?.task], worker: "backend",
      })));
      await sleep(300_000);
      process.exit(0);
    }
    if (ready) break;
    if (data.changed === true) await sleep(300);
  }
  event("error", { role, reason: "tasks scenario did not reach the end" });
  session.close();
  process.exit(1);
}

// A Freebuff worker: a person pastes its task, then a follow-up the same way.
async function freebuffCoordinator(session) {
  checkToolPolicy(session.tools, ["agent_spawn", "agent_assign", "agent_wait", "task_create", "task_complete"]);
  const call = async (name, args, timeoutMs = 15_000) => {
    const response = await session.callTool(name, args, timeoutMs);
    if (response.ok) return response.json ?? {};
    event("tool-error", { role, tool: name, reason: safe(response.text).slice(0, 300) });
    session.close();
    process.exit(1);
  };
  const finish = async (label, name) => {
    let since;
    for (let round = 0; round < 60; round++) {
      const data = await call("agent_wait", { seconds: 10, ...(since ? { since } : {}) }, 25_000);
      since = data.cursor ?? since;
      const run = (data.agents ?? []).find((agent) => agent.name === name);
      event("wait-return", { role, label, status: run?.status ?? null, next: data.next ?? null });
      if (run?.reportState === "done") {
        await gate(`complete-${label}`);
        await call("task_complete", { name, revision: run.revision });
        event("completed", { role, label });
        return;
      }
      await sleep(300);
    }
    event("error", { role, reason: `${label} was never reported` });
    process.exit(1);
  };
  const first = await call("task_create", { title: "Fix the icon", requestId: "fb-1" });
  const spawned = await call("agent_spawn", {
    name: "helper", provider: "freebuff", title: "Fix the icon", brief: "Change the icon.", requestId: "fb-spawn", task: first.task,
  });
  event("proposed", { role, label: "first", next: spawned.next ?? null });
  await finish("first", "helper");
  const second = await call("task_create", { title: "Check the icon", requestId: "fb-2" });
  const assigned = await call("agent_assign", {
    name: "helper", title: "Check the icon", brief: "Check the icon.", requestId: "fb-assign", task: second.task,
  });
  event("proposed", { role, label: "second", next: assigned.next ?? null });
  await finish("second", "helper");
  await sleep(300_000);
}

// Looks at a Freebuff worker and at one a person opened, then waits for the end.
async function monitorCoordinator(session) {
  const call = async (name, args, timeoutMs = 15_000) => {
    const response = await session.callTool(name, args, timeoutMs);
    if (!response.ok) event("tool-error", { role, tool: name, reason: safe(response.text).slice(0, 300) });
    return response.json ?? {};
  };
  const first = await call("task_create", { title: "Fix the icon", requestId: "mo-1" });
  await call("agent_spawn", {
    name: "helper", provider: "freebuff", title: "Fix the icon", brief: "Change the icon.", requestId: "mo-spawn", task: first.task,
  });
  event("proposed", { role, label: "monitor" });
  for (const label of ["running", "quiet"]) {
    await gate(`look-${label}`, 240_000);
    event("look", {
      role, label,
      terminals: await call("list_terminals", {}),
      agents: await call("agent_list", {}),
      status: await call("agent_status", { name: "helper" }),
    });
  }
  let { cursor } = await call("agent_wait", { seconds: 1 });
  for (let round = 0; round < 60; round++) {
    const data = await call("agent_wait", { seconds: 10, since: cursor }, 25_000);
    cursor = data.cursor ?? cursor;
    event("wait-return", { role, label: "monitor", changed: data.changed ?? null, agents: data.agents ?? [], tasks: data.tasks ?? [] });
    if ((data.agents ?? []).some((agent) => agent.status === "gone")) break;
  }
  event("look", { role, label: "ended", terminals: await call("list_terminals", {}), agents: await call("agent_list", {}) });
  await sleep(300_000);
}

// Calls a custom agent by the name in the start text, and once by a wrong one.
async function namesCoordinator(session) {
  const call = async (name, args) => {
    const response = await session.callTool(name, args, 15_000);
    return { ok: response.ok, text: safe(response.text).slice(0, 2000), json: response.json };
  };
  const names = (/Agents turned on: (.+)\./.exec(brief)?.[1] ?? "").split(", ");
  const spawn = (provider, requestId) => call("agent_spawn", {
    name: "helper", provider, title: "Fix the icon", brief: "Change the icon.", requestId,
  });
  const wrong = await spawn("no-such-agent", "na-wrong");
  const asked = await spawn(names.at(-1), "na-spawn");
  event("proposed", { role, label: "names", names, wrong: wrong.text, ok: asked.ok, reason: asked.ok ? null : asked.text });
  await gate("look", 120_000);
  event("look", {
    role, label: "names",
    agents: (await call("agent_list", {})).json,
    status: (await call("agent_status", { name: "helper" })).json,
    tasks: (await call("task_list", {})).json,
  });
  await sleep(300_000);
}

// Two workers at a time, one that reports its result and one that does not. The
// test says when each is stopped by this coordinator or ends by itself.
async function stoppedCoordinator(session) {
  const call = async (name, args) => {
    const response = await session.callTool(name, args, 15_000);
    if (!response.ok) event("tool-error", { role, tool: name, reason: safe(response.text).slice(0, 300) });
    return response.json ?? {};
  };
  for (const by of ["coordinator", "person", "itself", "done"]) {
    await gate(`spawn-${by}`, 240_000);
    for (const kind of ["reported", "silent"]) {
      const name = `${by}-${kind}`;
      const spawned = await call("agent_spawn", {
        name, provider: "codex", title: name, brief: name, requestId: `st-${name}`,
      });
      event("proposed", { role, label: name, status: spawned.status ?? null });
    }
    if (by !== "coordinator") continue;
    for (const kind of ["reported", "silent"]) {
      await gate(`stop-${kind}`, 240_000);
      const stopped = await call("agent_stop", { name: `${by}-${kind}`, requestId: `st-stop-${kind}` });
      event("stopped", { role, label: kind, status: stopped.status ?? null });
    }
  }
  await sleep(300_000);
}

// New work goes to a free worker first (#547): one tab and one session per
// worker over many tasks, a second worker only when the first one is busy.
async function reuseCoordinator(session) {
  const call = async (name, args, label) => {
    const response = await session.callTool(name, args, 15_000);
    const answer = response.ok ? response.json ?? {} : { status: "error", reason: safe(response.text).slice(0, 300) };
    if (label) event("answer", { role, label, answer });
    return answer;
  };
  let n = 0;
  const spawn = (label, name, provider, brief, more = {}) =>
    call("agent_spawn", { name, provider, title: brief, brief, requestId: `re-${++n}`, ...more }, label);
  const assign = (label, name, brief) =>
    call("agent_assign", { name, title: brief, brief, requestId: `re-${++n}` }, label);
  const finish = async (name) => {
    for (let round = 0; round < 300; round++) {
      const run = await call("agent_status", { name });
      if (run.reportState === "done") {
        await gate(`complete-${run.title.replaceAll(" ", "-")}`, 240_000);
        await call("task_complete", { name, revision: run.revision });
        event("completed", { role, label: run.title, run: await call("agent_status", { name }) });
        return;
      }
      await sleep(200);
    }
    event("error", { role, reason: `${name} was never done` });
  };
  if (scenario().startsWith("groups")) {
    const four = [["one", "opencode", "g one"], ["review", "codex", "g codex"], ["two", "opencode", "g two"], ["four", "codex", "g four"], ["five", "opencode", "g five"]];
    for (const [at, [name, provider, brief]] of four.entries()) {
      await gate(`spawn-${at + 1}`, 240_000);
      await spawn(`s-${at + 1}`, name, provider, brief, { newWorker: true });
    }
    await finish("one");
    await gate("assign-1", 240_000);
    await assign("a-1", "one", "g again");
    // It waits for the person's approval first: until then "one" is the old run.
    await gate("again-runs", 240_000);
    await finish("one");
    await finish("four");
    await gate("stop-four", 240_000);
    await call("agent_stop", { name: "four", requestId: "g-stop" }, "stop-four");
    await gate("assign-2", 240_000);
    await assign("a-2", "one", "g third");
    await sleep(300_000);
  }
  await gate("begin", 240_000);
  await spawn("oc-1", "builder", "opencode", "oc one");
  await finish("builder");
  await spawn("oc-refused", "builder-b", "opencode", "oc two");
  await assign("oc-2", "builder", "oc two");
  await finish("builder");
  await gate("parallel", 240_000);
  await assign("oc-3", "builder", "oc three");
  await spawn("oc-parallel", "builder-b", "opencode", "oc four");
  await finish("builder");
  await finish("builder-b");
  await gate("claude", 240_000);
  await spawn("cc-1", "writer", "claude", "cc one");
  await finish("writer");
  // The fourth worker fills the Space.
  await spawn("cc-more", "extra", "claude", "cc more", { newWorker: true });
  await finish("extra");
  event("limit", { role, answer: await call("agent_spawn", { name: "pi", provider: "codex", brief: "x", requestId: "re-limit" }) });
  await gate("clicked", 240_000);
  await assign("cc-2", "writer", "cc two");
  await finish("writer");
  await gate("typed", 240_000);
  await call("agent_stop", { name: "builder-b", requestId: "re-stop" }, "stop");
  await call("agent_stop", { name: "extra", requestId: "re-stop-extra" }, "stop");
  await assign("cc-3", "writer", "cc three");
  await finish("writer-next");
  event("list", { role, agents: await call("agent_list", {}) });
  await sleep(300_000);
}

/** A worker with hooks, as the real ones: one session, resumed by its id. */
async function reuseWorker(report, call) {
  const session = p.resume ?? `ses_${process.pid}`;
  const pids = path.join(LOG_DIR, `${session}.pid`);
  const old = p.resume ? Number(fs.readFileSync(pids, "utf8")) : null;
  let oldAlive = false;
  try { if (old) oldAlive = process.kill(old, 0); } catch {}
  fs.writeFileSync(pids, `${process.pid}`);
  const hook = (name) => {
    const sent = spawnSync(process.env.TYLLER_CLI, ["hook", NAME, name], { input: JSON.stringify({ session_id: session, prompt: "x" }), encoding: "utf8" });
    if (sent.status !== 0) event("hook-failed", { role, name, reason: safe(sent.stderr).slice(0, 200) });
  };
  const head = reportHead();
  if (process.stdin.isTTY) process.stdin.setRawMode(true);
  process.stdin.on("data", (chunk) => {
    const typed = chunk.toString().replace(/\x1b\[[<?>][0-9;]*[A-Za-z]|\x1b\[[IO]/g, "");
    event("input", { role, head, typed: typed.length });
    if (typed) process.stdout.write(typed);
  });
  process.stdout.write(`\x1b[?1000h\x1b[?1006h${NAME} works on: ${head}\r\n`);
  hook("SessionStart");
  hook("UserPromptSubmit");
  event("task", { role, head, session, resumed: !!p.resume, pid: process.pid, oldAlive });
  if (scenario() === "brief") await briefWorker(call, hook, head);
  if (scenario() === "split") await splitWorker({ call, event: (name, data) => event(name, { role, ...data }), gate, sleep, head, brief, hook });
  await gate(`report-${head.replaceAll(" ", "-")}`, 240_000);
  if (head === "cc one" || head === "oc one") {
    // A file outside is refused with the way out, one inside by its full path is kept.
    fs.writeFileSync(path.join(HOME, "../outside.md"), "x");
    fs.mkdirSync("out", { recursive: true });
    fs.writeFileSync(`out/${NAME}.md`, "x");
    for (const file of [path.resolve(HOME, "../outside.md"), path.resolve(HOME, "../missing.md")])
      event("attached", { role, head, answer: await report("not yet", file) });
    await report(`Result of ${head}`, path.resolve(`out/${NAME}.md`));
  } else await report(`Result of ${head}`);
  hook("Stop");
  process.stdout.write(`Reported: ${head}\r\n> `);
  await sleep(600_000);
}

// Reports as its brief says, also once without what a done report needs.
async function briefWorker(call, hook, head) {
  event("brief", { role, head, text: brief });
  const say = async (label, op, args) => event("said", { role, head, label, text: await call(op, args) });
  await say("refused", "task_report", { message: "Fixed", state: "done", verified: null, files: null });
  await say("progress", "task_report", { message: `Half of ${head}` });
  await gate(`done-${head.replaceAll(" ", "-")}`, 240_000);
  await say("done", "task_report", { message: `Result of ${head}`, state: "done", verified: "Ran it twice.", files: "a.txt" });
  await say("again", "task_list", {});
  hook("Stop");
  await sleep(600_000);
}

// One worker for each way to report; each gets a follow-up on the same task.
async function briefCoordinator(session) {
  const call = async (name, args) => (await session.callTool(name, args, 15_000)).json ?? {};
  // Case brief-real: "claude" is the real program there, with one short task.
  const real = scenario() === "brief-real";
  const texts = (name) => real ? {
    first: { brief: "Write the file hello.txt with the single word hello in it. Report progress once before you write it.", doneMeans: "hello.txt holds the word hello." },
    second: { brief: "Add the word again as a second line of the file you wrote before. Name that file in your report.", doneMeans: "The file has two lines: hello and again." },
  } : { first: { brief: `${name} first` }, second: { brief: `${name} second` } };
  await gate("begin", 240_000);
  const lacks = await session.callTool("agent_spawn", { name: "lacks", provider: "opencode", brief: "Do it.", doneMeans: null, requestId: "br-lacks" });
  event("said", { role, head: "lacks", label: "refused", text: lacks.text });
  for (const [name, provider] of real ? [["real", "claude"]] : [["shell", "opencode"], ["tools", "claude"]]) {
    const { task } = await call("task_create", { title: `Work of ${name}`, requestId: `br-${name}` });
    const reported = async () => {
      for (let round = 0; round < 1500; round++) {
        const run = await call("agent_status", { name });
        if (run.report && !run.reportState) event("progress", { role, label: name, text: run.report });
        if (run.reportState === "done") return event("read", { role, label: name, run });
        await sleep(200);
      }
      event("error", { role, reason: `${name} was never done` });
    };
    await call("agent_spawn", { name, provider, task, ...texts(name).first, requestId: `br-1-${name}` });
    await reported();
    await gate(`follow-${name}`, 240_000);
    event("answer", { role, label: name, answer: await call("agent_assign", { name, task, ...texts(name).second, requestId: `br-2-${name}` }) });
    await gate(`done-${name}-second`, 240_000);
    await sleep(1500);
    await reported();
  }
  await sleep(300_000);
}

async function stoppedWorker(session) {
  const name = /(coordinator|person|itself|done)-(reported|silent)/.exec(reportHead())?.[0];
  console.log(`Last screen of ${name}`);
  if (name?.endsWith("reported"))
    await session.callTool("task_report", { message: `Result of ${name}`, state: "done" });
  event("ready", { role, label: name });
  await gate(`exit-${name}`, 300_000);
  process.exit(0);
}

async function tasksWorker(session) {
  checkToolPolicy(session.tools, ["task_report", "task_inbox"]);
  if (NAME === "claude") checkClaudeAllowed(p.allowedTools, ["task_report", "task_inbox"]);
  const briefHead = reportHead();
  if (/front end/i.test(briefHead)) {
    const sent = await session.callTool("task_report", { message: "Building the front end.", state: "progress" });
    if (!sent.ok) {
      event("tool-error", { role, tool: "task_report", reason: safe(sent.text).slice(0, 300) });
      session.close();
      process.exit(1);
    }
    event("reported", { role, task: briefHead, via: "mcp", state: "progress" });
    fs.writeFileSync(path.join(LOG_DIR, "frontend.pid"), `${process.pid}\n`);
    // Runs until the person cancels the task and the host stops this terminal.
    await sleep(300_000);
    process.exit(0);
  }
  await gate("question");
  const question = await session.callTool("task_report", {
    message: "Which delimiter should the CSV import use?", state: "question",
  });
  if (!question.ok) {
    event("tool-error", { role, tool: "task_report", reason: safe(question.text).slice(0, 300) });
    session.close();
    process.exit(1);
  }
  event("reported", { role, task: briefHead, via: "mcp", state: "question" });
  // The answer arrives in the worker's inbox, the ordinary way.
  const messages = await pollInbox(session, 120_000);
  if (!messages) {
    event("error", { role, reason: "no answer arrived in the inbox" });
    session.close();
    process.exit(1);
  }
  event("answered", { role, messages: messages.length });
  await session.callTool("task_report", { message: "Using the answer; importing.", state: "progress" });
  event("reported", { role, task: briefHead, via: "mcp", state: "progress" });
  await sleep(900);
  fs.mkdirSync("out", { recursive: true });
  fs.writeFileSync("out/result.txt", "CSV rows: 3\n");
  const done = await session.callTool("task_report", { message: "CSV import fixed.", state: "done", artifact: "out/result.txt" });
  if (!done.ok) {
    event("tool-error", { role, tool: "task_report", reason: safe(done.text).slice(0, 300) });
    session.close();
    process.exit(1);
  }
  event("reported", { role, task: briefHead, via: "mcp", state: "done" });
  // Stay open so the coordinator can complete the run it just read.
  await sleep(240_000);
  process.exit(0);
}

async function runMcp() {
  const session = await mcpSession(server);
  const toolNames = session.tools.map((tool) => tool.name).sort();
  event("mcp-tools", { role, tools: toolNames });
  if (scenario() === "freebuff" && role === "coordinator") await freebuffCoordinator(session);
  if (scenario() === "monitor" && role === "coordinator") await monitorCoordinator(session);
  if (scenario() === "names" && role === "coordinator") await namesCoordinator(session);
  if (scenario() === "approval-space" && role === "coordinator" && NAME === "claude") {
    const task = (await session.callTool("task_create", { title: "Choose a colour", requestId: "own-1" })).json;
    const update = await session.callTool("task_update", { task: task.task, revision: task.revision, status: "needs_you", note: "Which one?" });
    event("needs-you", { role, ok: update.ok, reason: safe(update.text).slice(0, 300) });
    await gate("never", 600_000);
  }
  if (scenario() === "small" && role === "coordinator") {
    const ask = async (title, n, before) => {
      const task = (await session.callTool("task_create", { title, requestId: `task-${n}` })).json;
      const status = await before?.(task.task);
      const update = await session.callTool("task_update", { task: task.task, revision: task.revision, status: "needs_you", note: `Needs an answer ${n}` });
      return { ok: update.ok, status };
    };
    const one = await ask("Add a worker", 1, async (task) =>
      (await session.callTool("agent_spawn", { name: "w1", provider: "opencode", brief: "Stand by.", requestId: "small-1", task }, 15_000)).json.status);
    const two = await ask("Choose a colour", 2);
    event("small-ready", { role, ok: one.ok && two.ok, status: one.status });
    await gate("never", 600_000);
  }
  if (scenario().startsWith("approval") && role === "coordinator") {
    await approvalCoordinator({
      spawn: async (a) => (await session.callTool("agent_spawn", a, 15_000)).json,
      wait: async (seconds) => (await session.callTool("agent_wait", { seconds }, 15_000)).json,
    });
  }
  if (scenario() === "stopped") await (role === "coordinator" ? stoppedCoordinator : stoppedWorker)(session);
  if (scenario().startsWith("brief") && role === "coordinator") await briefCoordinator(session);
  if (/^(always|split)/.test(scenario()) && role === "coordinator") await (scenario() === "always" ? alwaysCoordinator : splitCoordinator)({
    call: async (name, args) => (await session.callTool(name, args, 15_000)).json ?? {},
    event: (name, data) => event(name, { role, ...data }), gate, sleep, real: scenario() === "split-real",
  });
  if (/^(always|brief|reuse|split|groups.*)$/.test(scenario())) {
    await (role === "coordinator" ? reuseCoordinator(session)
      : reuseWorker(async (message, artifact) =>
        (await session.callTool("task_report", { message, state: "done", ...(artifact ? { artifact } : {}) })).text,
      async (op, args) => (await session.callTool(op, args)).text));
  }
  if (scenario() === "tasks") {
    if (role === "coordinator") await tasksCoordinator(session);
    else await tasksWorker(session);
  }
  if (role === "coordinator") {
    checkToolPolicy(session.tools, ["agent_spawn", "agent_wait"]);
    if (NAME === "claude") checkClaudeAllowed(p.allowedTools, ["agent_spawn", "agent_wait"]);
    const specs = scenario() === "one"
      ? [{ name: "helper", provider: "antigravity", title: "Icon pass", brief: "Change the icon." }]
      : [
          { name: "backend", provider: "claude", title: "Fix CSV import", brief: "Fix the import." },
          { name: "tests", provider: "codex", title: "Add tests.", brief: "Add tests." },
        ];
    for (const spec of specs) {
      const response = await session.callTool("agent_spawn", {
        name: spec.name, provider: spec.provider, title: spec.title, brief: spec.brief, requestId: `coord-${spec.name}`,
      });
      if (!response.ok) {
        event("tool-error", { role, tool: "agent_spawn", name: spec.name, reason: safe(response.text).slice(0, 300) });
        session.close();
        process.exit(1);
      }
      event("proposed", { role, name: spec.name, provider: spec.provider, status: response.json?.status ?? null });
    }
    let since;
    for (let round = 0; round < 24; round++) {
      const args = { seconds: 10 };
      if (since) args.since = since;
      const response = await session.callTool("agent_wait", args, 25_000);
      if (!response.ok) {
        event("tool-error", { role, tool: "agent_wait", reason: safe(response.text).slice(0, 300) });
        session.close();
        process.exit(1);
      }
      const data = response.json ?? {};
      if (data.cursor) since = data.cursor;
      const agents = Array.isArray(data.agents) ? data.agents : (data.agents?.agents ?? []);
      const seen = agents.map((agent) => ({ name: agent.name, report: agent.report != null, complete: agent.complete ?? false }));
      event("wait-return", { role, changed: data.changed ?? null, seen });
      const done = specs.every((spec) => agents.some((agent) => agent.name === spec.name && agent.report != null));
      if (done) {
        const result = { mode: "mcp", names: specs.map((spec) => spec.name), seen, changed: data.changed ?? true, tools: toolNames };
        fs.writeFileSync(path.join(LOG_DIR, `wait-returned-${process.pid}.json`), safe(JSON.stringify(result)));
        event("wait-returned", { role, names: result.names });
        session.close();
        await sleep(1500);
        process.exit(0);
      }
      if (data.changed === true) await sleep(500);
    }
    event("error", { role, reason: "agent_wait did not see both reports" });
    session.close();
    process.exit(1);
  }
  // worker
  checkToolPolicy(session.tools, ["task_report", "task_inbox"]);
  if (NAME === "claude") checkClaudeAllowed(p.allowedTools, ["task_report", "task_inbox"]);
  const message = `done: ${reportHead()}`.slice(0, 2000);
  const report = await session.callTool("task_report", { message, state: "progress" });
  if (!report.ok) {
    event("tool-error", { role, tool: "task_report", reason: safe(report.text).slice(0, 300) });
    session.close();
    process.exit(1);
  }
  const inbox = await session.callTool("task_inbox", {});
  event("reported", { role, task: reportHead(), via: "mcp", inbox: inbox.ok });
  session.close();
  await sleep(2500);
  process.exit(0);
}

// Proposes one worker whenever the test asks, and says what waiting for it answers.
async function approvalCoordinator(call) {
  for (let n = 1; n < 20; n++) {
    await gate(`ask-${n}`, 240_000);
    const ask = n === 1 && call.first ? call.first : call.spawn;
    event("asked", { role, n, answer: await ask({ name: `w${n}`, provider: n === 2 ? "kilo" : "opencode", brief: `Stand by ${n}.`, requestId: `ap-${n}` }) });
    event("waited", { role, n, answer: await call.wait(1) });
  }
}

async function runCliAgent() {
  if (scenario().startsWith("approval") && role === "coordinator") {
    const program = programFrom(brief);
    await approvalCoordinator({
      // The first worker by nothing but the refusal of a next task for it.
      first: (a) => {
        const refused = shellRun(`${program} agent assign --tab ${a.provider} --brief ${shq(a.brief)} --done-means 'It was looked at.' --request-id ${a.requestId}`);
        const message = parseCli(refused.out, refused.err)?.error?.message ?? "";
        const command = /`(.+?)`/.exec(message)?.[1] ?? "";
        event("refused", { role, code: refused.code, message, command });
        return runCli(command.replace('"<text>"', shq(a.brief)), "the command of the refusal").result;
      },
      spawn: (a) => runCli(`${program} agent spawn --tab ${a.name} --provider ${a.provider} --brief ${shq(a.brief)} --done-means 'It was looked at.' --request-id ${a.requestId}`, a.name).result,
      wait: (seconds) => runCli(`${program} agent wait --seconds ${seconds}`, "agent wait").result,
    });
  }
  if (role === "coordinator") {
    const program = programFrom(brief);
    if (!program) {
      event("error", { role, reason: "no CLI program in the start text" });
      process.exit(1);
    }
    const specs = scenario() === "one"
      ? [{ name: "helper", provider: "antigravity", title: "Icon pass", brief: "Change the icon." }]
      : [
          { name: "backend", provider: "claude", title: "Fix CSV import", brief: "Fix the import." },
          { name: "tests", provider: "codex", title: "Add tests.", brief: "Add tests." },
        ];
    for (const spec of specs) {
      const command = `${program} agent spawn --tab ${shq(spec.name)} --title ${shq(spec.title)} --provider ${shq(spec.provider)} --brief ${shq(spec.brief)} --done-means 'It was looked at.' --request-id ${shq(`coord-${spec.name}`)}`;
      const answer = runCli(command, `agent spawn ${spec.name}`);
      event("proposed", { role, name: spec.name, provider: spec.provider, status: answer.result?.status ?? null });
    }
    let since;
    for (let round = 0; round < 24; round++) {
      const command = `${program} agent wait --seconds 10${since ? ` --since ${shq(since)}` : ""}`;
      const answer = runCli(command, "agent wait");
      const data = answer.result ?? {};
      if (data.cursor) since = data.cursor;
      const agents = Array.isArray(data.agents) ? data.agents : (data.agents?.agents ?? []);
      const seen = agents.map((agent) => ({ name: agent.name, report: agent.report != null, complete: agent.complete ?? false }));
      event("wait-return", { role, changed: data.changed ?? null, seen });
      const done = specs.every((spec) => agents.some((agent) => agent.name === spec.name && agent.report != null));
      if (done) {
        const result = { mode: "cli", names: specs.map((spec) => spec.name), seen, changed: data.changed ?? true };
        fs.writeFileSync(path.join(LOG_DIR, `wait-returned-${process.pid}.json`), safe(JSON.stringify(result)));
        event("wait-returned", { role, names: result.names });
        await sleep(1500);
        process.exit(0);
      }
      if (data.changed === true) await sleep(500);
    }
    event("error", { role, reason: "agent wait did not see both reports" });
    process.exit(1);
  }
  const program = programFrom(brief);
  if (!program) {
    event("error", { role, reason: "no CLI program in the report line" });
    process.exit(1);
  }
  if (/^(always|brief|reuse|split|groups.*)$/.test(scenario())) {
    await reuseWorker((message, file) => {
      const sent = shellRun(`${program} task report --message ${shq(message)} --state done ${DONE_FLAGS}${file ? ` --artifact ${shq(file)}` : ""}`);
      return sent.out + sent.err;
    }, (op, args) => {
      const flags = Object.entries(whole(op, args)).map(([key, value]) => ` --${{ name: "tab", doneMeans: "done-means", requestId: "request-id", questionRevision: "question-revision" }[key] ?? key} ${shq(value)}`).join("");
      const sent = shellRun(`${program} ${op.replace("_", " ")}${flags}`);
      return sent.out + sent.err;
    });
  }
  const message = `done: ${reportHead()}`.slice(0, 2000);
  runCli(`${program} task report --message ${shq(message)} --state progress`, "task report");
  event("reported", { role, task: reportHead(), via: "cli" });
  if (scenario() === "names") await sleep(300_000);
  await sleep(2500);
  process.exit(0);
}

try {
  if (server) await runMcp();
  else await runCliAgent();
} catch (error) {
  event("error", { role, reason: safe(error?.message ?? error).slice(0, 400) });
  process.exit(1);
}
