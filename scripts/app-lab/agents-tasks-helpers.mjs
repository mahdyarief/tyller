import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { randomBytes } from "node:crypto";

export const HERE = import.meta.dirname;
export const REPO = path.resolve(HERE, "../..");
export const FAKES = path.join(REPO, "src-tauri/tests/fakes");
export const TMP = process.env.REACH_TMP || path.join(os.homedir(), "tmp");
// The build under test and the installed release may have different app
// identifiers, so different folder names; the copy is renamed for each of them.
export const BASE_ID = "io.github.mahdyarief.tyller";
// Browsers trust 127.0.0.1 like HTTPS. Under this name /app is what a person
// gets over plain HTTP: a page without navigator.clipboard.
export const PLAIN_HOST = "tyller.test";
export const PAIR_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
export const CUSTOM_ID = "custom-5a3i2f3v2v0p";
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export function fail(message) {
  console.log(`FAIL ${message}`);
  process.exitCode = 1;
  throw new Error(message);
}
export function check(name, ok, detail = "") {
  console.log(`${ok ? "ok" : "FAIL"} ${name}${detail ? ` — ${detail}` : ""}`);
  if (!ok) {
    process.exitCode = 1;
    throw new Error(`${name}: ${detail}`);
  }
}
export function note(text) {
  console.log(`note ${text}`);
}
export function randomCode() {
  let out = "";
  for (const byte of randomBytes(6)) out += PAIR_ALPHABET[byte % PAIR_ALPHABET.length];
  return out;
}
export function readJsonLines(file) {
  if (!fs.existsSync(file)) return [];
  const lines = fs.readFileSync(file, "utf8").split("\n").filter(Boolean);
  const out = [];
  for (const line of lines) {
    try { out.push(JSON.parse(line)); } catch {}
  }
  return out;
}
export function firstLine(text) {
  return String(text ?? "").split("\n").map((line) => line.trim()).find(Boolean)?.slice(0, 220) ?? "";
}

export function parseArgs(argv) {
  const options = {
    binary: path.join(REPO, "../target-agent-resume/debug/tyller"),
    web: path.join(REPO, "web"),
    cli: null,
    base: "",
    out: path.join(TMP, "agent-tasks-e2e"),
    keep: false,
    port: null,
    case: "tasks",
  };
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
    else if (arg === "--base" || arg.startsWith("--base=")) options.base = value("--base");
    else if (arg === "--out" || arg.startsWith("--out=")) options.out = value("--out");
    else if (arg === "--keep") options.keep = true;
    else if (arg === "--case" || arg.startsWith("--case=")) options.case = value("--case");
    else if (arg === "--port" || arg.startsWith("--port=")) options.port = Number(value("--port"));
    else if (arg === "--help" || arg === "-h") {
      console.log("usage: agents-tasks.mjs --binary PATH [--web DIR] [--cli PATH] [--base PATH] [--out DIR]");
      process.exit(0);
    } else fail(`unknown option ${arg}`);
  }
  options.binary = path.resolve(options.binary);
  if (!fs.existsSync(options.binary)) fail(`binary not found: ${options.binary}`);
  if (options.web) options.web = path.resolve(options.web);
  if (!options.cli) {
    const sibling = path.join(path.dirname(options.binary), "tyller-cli");
    if (fs.existsSync(sibling)) options.cli = sibling;
  }
  if (options.cli) options.cli = path.resolve(options.cli);
  if (!options.cli || !fs.existsSync(options.cli)) fail("tyller-cli not found next to the binary; pass --cli PATH");
  // Without --base: the release build beside the tested debug build.
  options.base = path.resolve(options.base || path.join(path.dirname(options.binary), "../release/tyller"));
  options.out = path.resolve(options.out);
  return options;
}

export async function freePort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

export async function portFree(port) {
  try {
    await fetch(`http://127.0.0.1:${port}/`, { signal: AbortSignal.timeout(500) });
    return false;
  } catch {
    return true;
  }
}

export async function waitPortFree(port, ms = 20_000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await portFree(port)) return true;
    await sleep(300);
  }
  return false;
}
