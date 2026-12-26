import fs from "node:fs";
import net from "node:net";
import { randomBytes } from "node:crypto";

const PAIR_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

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
/** The first paired device can enable orchestration in Settings for its active Space. */
export async function enableAgents(page, space = "Default") {
  const button = page.locator("button[title=Agents][aria-expanded]");
  if (await button.isVisible()) return;
  await page.evaluate(() => (location.hash = "#settings/orchestration"));
  const toggle = page.getByRole("switch", { name: `Agent Orchestration for ${space}`, exact: true });
  await toggle.waitFor();
  if (!(await toggle.isChecked())) await toggle.click();
  await page.waitForFunction(() => document.querySelector('[role="switch"][aria-checked="true"]'));
  await page.evaluate(() => (location.hash = ""));
  await button.waitFor();
}

export async function closePanel(run, page) {
  const panel = run.panel(page);
  if (await panel.isVisible().catch(() => false)) await panel.getByRole("button", { name: "Close", exact: true }).click();
}
