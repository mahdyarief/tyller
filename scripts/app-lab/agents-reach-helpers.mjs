import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fail, portFree } from "./lab-common.mjs";

export const HERE = import.meta.dirname;
export const REPO = path.resolve(HERE, "../..");
export const FAKES = path.join(REPO, "src-tauri/tests/fakes");
export const TMP = process.env.REACH_TMP || path.join(os.homedir(), "tmp");
export const PAIR_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));


export function parseArgs(argv) {
  const options = { binary: null, web: null, cli: null, cases: ["all"], a: false, b: false, c: false, keep: false, port: null };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const value = (name) => {
      const eq = arg.indexOf("=");
      if (eq > 0) return arg.slice(eq + 1);
      if (i + 1 >= argv.length || argv[i + 1].startsWith("--")) fail(`${name} needs a value`);
      return argv[++i];
    };
    if (arg === "--binary" || arg.startsWith("--binary=")) options.binary = value("--binary");
    else if (arg === "--web" || arg.startsWith("--web=")) options.web = value("--web");
    else if (arg === "--cli" || arg.startsWith("--cli=")) options.cli = value("--cli");
    else if (arg === "--case" || arg.startsWith("--case=")) options.cases = value("--case").split(",").map((s) => s.trim()).filter(Boolean);
    else if (arg === "--a" || arg === "--condition=a" || arg === "--condition=A") options.a = true;
    else if (arg === "--b" || arg === "--condition=b" || arg === "--condition=B") options.b = true;
    else if (arg === "--c" || arg === "--condition=c" || arg === "--condition=C") options.c = true;
    else if (arg.startsWith("--condition=")) {
      const set = value("--condition").toUpperCase();
      if (set === "NONE") {}
      else if (/^[ABC,]+$/.test(set)) {
        options.a = options.a || set.includes("A");
        options.b = options.b || set.includes("B");
        options.c = options.c || set.includes("C");
      } else fail(`unknown condition ${set}`);
    } else if (arg === "--keep") options.keep = true;
    else if (arg === "--port" || arg.startsWith("--port=")) options.port = Number(value("--port"));
    else if (arg === "--help" || arg === "-h") {
      console.log("usage: agents-reach.mjs --binary PATH [--web DIR] [--case main|agy|exit|refused|slowstart|all] [--a] [--b] [--c]");
      process.exit(0);
    } else if (arg.startsWith("-")) fail(`unknown option ${arg}`);
    else if (!options.binary) options.binary = arg;
    else if (!options.web) options.web = arg;
    else fail(`unexpected argument ${arg}`);
  }
  if (process.env.REACH_FAKE_A && !["0", "false", ""].includes(process.env.REACH_FAKE_A.toLowerCase())) options.a = true;
  if (process.env.REACH_FAKE_B && !["0", "false", ""].includes(process.env.REACH_FAKE_B.toLowerCase())) options.b = true;
  if (process.env.REACH_FAKE_C && !["0", "false", ""].includes(process.env.REACH_FAKE_C.toLowerCase())) options.c = true;
  if (!options.binary) fail("--binary PATH is required (or the first positional argument)");
  options.binary = path.resolve(options.binary);
  if (!fs.existsSync(options.binary)) fail(`binary not found: ${options.binary}`);
  if (options.web) options.web = path.resolve(options.web);
  if (!options.cli) {
    const sibling = path.join(path.dirname(options.binary), "tyller-cli");
    if (fs.existsSync(sibling)) options.cli = sibling;
  }
  if (options.cli) options.cli = path.resolve(options.cli);
  if (!options.cli || !fs.existsSync(options.cli)) fail("tyller-cli not found next to the binary; pass --cli PATH");
  if (options.cases.includes("all")) options.cases = ["main", "agy", "slowstart"]; // exit and refused read the terminal coordinator page, gone since 1.2
  return options;
}

/** S1's CLI verbs run before Tauri; the old binary panics on GTK instead. */
export function detectNewHost(binary) {
  const env = { PATH: "/usr/bin:/bin", HOME: "/nonexistent-agents-reach", LANG: "C.UTF-8" };
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  const result = spawnSync(binary, ["agent", "list"], { env, encoding: "utf8", timeout: 8000 });
  const out = `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
  return /no_context|TYLLER_CONTROL_ADDR must be set/.test(out) && !/Gtk|GTK|GdkDisplay|gtk/i.test(out);
}



export async function waitPortFree(port, ms = 30_000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await portFree(port)) return;
    await sleep(500);
  }
  fail(`port ${port} on 127.0.0.1 is busy (another run owns it)`);
}


