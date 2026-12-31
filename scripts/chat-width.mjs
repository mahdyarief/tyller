// Every kind of row in the Coordinator chat, with text that is too long for a
// phone. The chat may never scroll sideways; only code blocks and tables may,
// inside their own box. jsdom has no layout, so this needs a real browser.
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { createServer } from "vite";
import { inspectMenu, inspectTaskCard } from "./chat-task-card.mjs";

const root = fileURLToPath(new URL("../web", import.meta.url));
const out = process.env.TYLLER_VISUAL_OUT;
const preview = `
import "@/app/styles/globals.css";
import "@/features/orchestration/panel-controls.css";
import "@/app/styles/mobile.css";
import { render } from "@solidjs/web";
import { CoordinatorChat } from "@/features/orchestration/CoordinatorChat";
import { session } from "/src/chat-width-data.ts";
render(() => <div style={{ height: "100vh", display: "flex" }} class="agents-ui bg-koma-bg text-koma-fg">
  <div class="flex min-w-0 flex-1 flex-col"><CoordinatorChat spaceId="a" activationEpoch={4} session={session} toggleTasks={() => {}} /></div>
</div>, document.getElementById("root"));`;
const data = `
import { reply } from "/src/features/orchestration/coordinator-chat/fixtures.ts";
const phrase = "Check the result of the URL sync for Question against the last merge and close the task once all criteria are met ";
const word = "unbroken_title_".repeat(12);
const url = "https://example.org/" + "a1b2c3d4e5f6".repeat(14) + "?q=" + "9f8e7d6c".repeat(8);
const file = "/home/someone/projects/" + "deeply-nested-folder/".repeat(8) + "coordinator-chat.test.tsx";
const all = [phrase, word, url, file].join(" ");
const markdown = ["## " + word, all, "- " + url, "- \`" + file + "\`", "1. " + word, "> " + url, "[" + word + "](" + url + ")",
  "| " + Array(9).fill("A wide column").join(" | ") + " |\\n|" + "---|".repeat(9) + "\\n| " + Array(9).fill(word).join(" | ") + " |",
  "\`\`\`sh\\n" + ("run --with-a-long-option ").repeat(12) + "\\n" + url + "\\n\`\`\`"].join("\\n\\n");
const now = Date.now();
let seq = 0;
const records = [];
const add = (turn, item, extra = {}) => records.push({ seq: ++seq, version: 1, revision: seq, turn, timestampMs: now - 60000 + seq * 200, source: "bot", engine: "codex", request: null, model: null, item, ...extra });
const user = (turn, text, extra) => add(turn, { kind: "user", text, fingerprint: "" }, extra);
const turn = (id, state, reason = null, more = {}) => add(id, { kind: "turn", state, reason, ...more });
const said = (id, text, shape) => add(id, { kind: "assistant", batch: 1, text, partial: false, truncated: true, shape });
const ended = (id, operation, receipt, success = true) => add(id, { kind: "effectEnded", operation, success, receipt: receipt && JSON.stringify(receipt) }, { source: operation === "ask_owner" ? "tool" : "bot" });

for (const [i, text] of [phrase, word, url, file].entries()) {
  const id = "tracked" + i;
  user(id, text);
  turn(id, "running");
  ended(id, "track_turn", { task: 20 + i, auto: true });
  said(id, text);
  turn(id, "completed", null, { stats: { input: 90000, output: 12000, total: 102000 } });
}
user("gone", phrase); ended("gone", "track_turn", { task: 99, auto: true }); turn("gone", "completed");
user("refused", phrase); ended("refused", "track_turn", { untracked: "queue_full" }, false); turn("refused", "completed");
user("about", "Task #20 x\\nComment: " + all, { request: "comment/20/1" }); turn("about", "completed");
user("steps", "Steps"); turn("steps", "running");
const before = markdown + "\\n\\n";
said("steps", before + markdown, { version: 1, total: 3, steps: [{ label: word, at: 0 }, { label: "read_file", at: before.length }, { label: url, at: before.length }], answer: { start: before.length, end: before.length + markdown.length } });
add("steps", { kind: "mindMap", title: all, file });
turn("steps", "completed");
user("auto", "Automatic turn · " + all, { source: "automatic" }); turn("auto", "completed");
ended("ask1", "ask_owner", { task: 30, revision: 1, question: all });
ended("ask2", "ask_owner", { task: 20, revision: 1, question: all, answer: all });
for (const [i, state] of ["progress", "question", "failed", "done"].entries()) {
  add(null, { kind: "worker", run: null, task: String(40 + i), summary: (i % 2 ? word : phrase) + " · in_progress" });
  add(null, { kind: "worker", run: "w" + i, task: String(40 + i), summary: "Owner message\\n" + all });
  add(null, { kind: "worker", run: "w" + i, task: String(40 + i), summary: "worker · " + state + " · " + markdown });
}
add(null, { kind: "worker", run: "listed", task: "21", summary: "worker · done · " + all });
const cardTitle = "Open task card with a long title " + phrase;
add(null, { kind: "worker", run: "w-open", task: "50", summary: "" });
add(null, { kind: "worker", run: null, task: null, summary: all });
add(null, { kind: "closed", task: 20, title: all, result: all, links: [url], followUp: { task: 21 } });
add(null, { kind: "memoryUpdated", document: word, fact: all, undo: "u", first: true });
add(null, { kind: "engineChanged", generation: 2, handover: { from: "codex", model: word, excerpts: 3, memory: true, cut: true } }, { model: word });
add(null, { kind: "newConversation" });
user("failed", all); turn("failed", "failed", "quota_exhausted"); ended("failed", word, undefined, false);
user("cut", all); turn("cut", "uncertain", "restart");
user("last", all); said("last", markdown);
ended("last", "offer", { next: { turn: "last", task: 20, revision: 1, generation: 2, request: all } });
turn("last", "completed", null, { stats: { input: 90000, output: 12000, total: 102000 } });

const task = (id, title, more = {}) => ({ id, title, status: "in_progress", setBy: "person", note: all, links: [url], runs: [], revision: 1, updatedAt: now, ...more });
const runs = [{ runId: "w-open", tabName: "studio-rest", provider: "codex", title: cardTitle, status: "running", revision: 2, tabId: 9, startedAt: now - 45_000, updatedAt: now - 5_000, report: "" }];
const tasks = [task(20, phrase), task(21, word), task(22, url), task(23, file),
  task(30, all, { status: "needs_you", decision: { revision: 1, question: all, choices: [phrase, word], recommended: word } }),
  task(31, all, { status: "needs_you", decision: { revision: 1, question: all, choices: [] } }),
  task(32, all, { status: "waiting" }),
  task(50, cardTitle, { runs: ["w-open"], revision: 2, updatedAt: now - 5_000, testPolicy: "must_pass",
    phases: [{ name: "plan", done: true, now: false }, { name: "execute", done: false, now: true }, { name: "review", done: false, now: false }, { name: "test", done: false, now: false }] })];
export const session = { key: "k", scope: { spaceId: "a", activationEpoch: 4 }, runs: () => runs, busy: () => false, confirmStop: () => undefined, setConfirmStop() {}, continuing: () => undefined, error: () => undefined, worktreeRoot: () => undefined, focus() {}, onOpenFile() {}, openContinue() {},
  catalog: () => ({ tasks, canSetStatus: true, canStart: true, finished: [] }), props: { name: word, openChatTask: location.hash === "#open" ? () => {} : undefined } };
export const useStateStreamToken = () => () => "open";
export const useTopic = () => ({ value: { activationEpoch: 4, generation: 2, revision: 1 } });
export const commands = { coordinatorChat: async () => reply({ engine: "codex", state: "completed", change: { activationEpoch: 4, generation: 2, revision: 1, activity: null, activityAt: now }, page: { records, nextBefore: null } }) };
`;

const server = await createServer({
  configFile: `${root}/vite.config.ts`, root, logLevel: "silent",
  server: { host: "127.0.0.1", port: 0, strictPort: false, open: false, hmr: false },
  plugins: [{
    name: "chat-width", enforce: "pre",
    resolveId: (id) => id.startsWith("/src/chat-width-") ? root + id : undefined,
    load(id) {
      if (id.endsWith("/chat-width-page.tsx")) return preview;
      if (id.endsWith("/chat-width-data.ts")) return data;
    },
    transform(code, id) {
      if (id.endsWith("/orchestration/CoordinatorChat.tsx")) return code.replace('"@/core/state"', '"/src/chat-width-data.ts"');
      if (id.endsWith("/orchestration/coordinator-chat/useChatWindow.ts")) return code.replace('"@/core/state"', '"/src/chat-width-data.ts"');
      if (id.endsWith("/orchestration/coordinator-chat/chatRequest.ts")) return code.replace('"@/core/bindings"', '"/src/chat-width-data.ts"');
    },
    configureServer: (s) => void s.middlewares.use("/app", (_, r) => {
      r.setHeader("Content-Type", "text/html");
      r.end('<!doctype html><html class="dark" lang="en"><head><link rel="stylesheet" href="/boot.css"></head><body><div id="root"></div><script type="module" src="/src/chat-width-page.tsx"></script></body></html>');
    }),
  }],
});

/** Every box of the chat that scrolls sideways and may not, with the rows that push it. */
function tooWide() {
  const over = (e) => e.scrollWidth > e.clientWidth;
  const section = document.querySelector('[role="log"]').closest("section");
  const boxes = [document.documentElement, ...[section, ...section.querySelectorAll("*")].filter((e) =>
    /auto|scroll/.test(getComputedStyle(e).overflowX) && !e.matches("pre, table"))];
  return boxes.filter(over).flatMap((box) => {
    const edge = box.getBoundingClientRect().left + box.clientWidth;
    const rows = [...box.querySelectorAll("*")].filter((e) => !e.closest("pre, table") && e.getBoundingClientRect().right > edge + 0.5);
    return [`${box.getAttribute("aria-label") ?? box.tagName}: ${box.scrollWidth} in ${box.clientWidth}`,
      ...rows.slice(0, 40).map((e) => `  ${e.tagName} +${Math.round(e.getBoundingClientRect().right - edge)} ${e.className} "${e.textContent.slice(0, 40)}"`)];
  });
}

const cases = [
  [320, true, "open"],
  [360, true, "open"],
  [390, true, "open"],
  [390, true, "plain"],
  [900, false, "open"],
  [900, false, "plain"],
  [1440, false, "open"],
  [1440, true, "open"],
];

let failed = false;
let browser;
try {
  await server.listen();
  browser = await chromium.launch({ executablePath: process.env.CHROME_PATH, args: ["--no-sandbox"] });
  const { port } = server.httpServer.address();
  await Promise.all(cases.map(async ([width, touch, hash]) => {
    const pointer = touch ? "coarse" : "fine";
    const label = `${width}-${pointer}`;
    const page = await browser.newPage({ viewport: { width, height: 844 }, hasTouch: touch, deviceScaleFactor: 2 });
    page.on("pageerror", (e) => { failed = true; console.log("page error", e.stack.slice(0, 600)); });
    if (touch) await (await page.context().newCDPSession(page)).send("Emulation.setEmulatedMedia", { features: [{ name: "pointer", value: "coarse" }] });
    await page.goto(`http://127.0.0.1:${port}/app#${hash}`);
    const log = page.getByRole("log");
    await log.getByText("Mind map ·").waitFor();
    await log.getByRole("group", { name: "Suggested next step" }).waitFor();
    await log.evaluate((e) => { for (const d of e.querySelectorAll("details")) d.open = true; });
    await page.waitForTimeout(500);
    const found = await page.evaluate(tooWide);
    const own = await log.evaluate((e) => [...e.querySelectorAll("pre, table")].filter((x) => x.scrollWidth > x.clientWidth).length);
    const rows = await log.locator("article").count();
    if (found.length || !own || rows < 20) failed = true;
    console.log(found.length ? "FAIL" : "ok  ", `${width} px, ${hash}: ${rows} rows, ${own} code blocks and tables scroll on their own`, found.length ? `\n${found.join("\n")}` : "");

    const issues = [];
    const card = await inspectTaskCard(page);
    if (card.missing) issues.push("Task #50 Open task card is missing");
    else {
      const compact = width < 768;
      const expectedRowGap = compact ? 2 : 6;
      if (Math.abs(card.rowGap - expectedRowGap) > 0.5)
        issues.push(`card row-gap ${card.rowGap} px, expected ${expectedRowGap}`);
      if (card.children !== 4) issues.push(`card has ${card.children} direct children, expected 4`);
      for (const [i, gap] of card.gaps.entries())
        if (Math.abs(gap - expectedRowGap) > 0.75)
          issues.push(`card gap ${i + 1} is ${gap.toFixed(1)} px, expected ${expectedRowGap}`);
      if (card.overflowX) issues.push(`card scrolls sideways: ${card.scrollWidth} in ${card.clientWidth}`);
      if (!card.titleLines || card.titleLines < 2)
        issues.push(`long title is ${card.titleLines ?? 0} line(s), expected 2+`);
      if (!card.phaseNow?.includes("Execute"))
        issues.push(`current phase is ${card.phaseNow ?? "missing"}, expected Execute`);
      if (!card.evidence?.text.includes("Tests must pass · Tests not checked"))
        issues.push(`evidence is ${card.evidence?.text ?? "missing"}`);
      if (!card.meta?.text.includes("studio-rest · Codex · <1 min · Task #50"))
        issues.push(`metadata is ${card.meta?.text ?? "missing"}`);
      if (!card.pill) issues.push("Running pill is missing");
      if (hash === "open") {
        const expectedMore = width < 640 ? 44 : 28;
        if (!card.more) issues.push("More menu button is missing");
        else {
          if (Math.abs(card.more.height - expectedMore) > 0.5)
            issues.push(`More button height ${card.more.height} px, expected ${expectedMore}`);
          if (!card.more.hit) issues.push("More button is not reachable at its center");
          if (touch && (card.more.targetWidth < 43.5 || card.more.targetHeight < 43.5))
            issues.push(`More touch target ${card.more.targetWidth.toFixed(1)} x ${card.more.targetHeight.toFixed(1)}, expected 44 x 44`);
        }
        if (!card.step) issues.push("Open task step is missing");
        else {
          if (Math.abs(card.step.height - 24) > 0.5)
            issues.push(`Open task visible height ${card.step.height} px, expected 24`);
          if (!card.step.hit) issues.push("Open task is not reachable at its center");
          if (touch && (card.step.targetWidth < 43.5 || card.step.targetHeight < 43.5))
            issues.push(`Open task touch target ${card.step.targetWidth.toFixed(1)} x ${card.step.targetHeight.toFixed(1)}, expected 44 x 44`);
        }
        const menu = await inspectMenu(page, out ? `${out}/task-card-menu-${label}.png` : undefined);
        if (!menu?.opened) issues.push("More menu did not open");
        else {
          if (!menu.items.length) issues.push("More menu has no items");
          if (menu.left < 0 || menu.top < 0 || menu.right > menu.viewport.width + 0.5 || menu.bottom > menu.viewport.height + 0.5)
            issues.push(`More menu is outside the viewport: ${JSON.stringify(menu)}`);
          if (menu.items.some((item) => item.bottom > menu.viewport.height + 0.5 || item.right > menu.viewport.width + 0.5))
            issues.push("a More menu item is outside the viewport");
        }
      }
    }
    if (issues.length) failed = true;
    console.log(issues.length ? "FAIL" : "ok  ", `task card ${label} ${hash}: cards=${card.missing ? 0 : 1}` +
      (card.missing ? "" : ` rowGap=${card.rowGap}px more=${card.more?.height ?? "-"}px step=${card.step?.height ?? "-"}px title=${card.titleLines}L`));
    for (const issue of issues) console.log(`  [${label}] ${issue}`);

    if (out) {
      fs.mkdirSync(out, { recursive: true });
      await log.evaluate((e) => { e.scrollTop = 0; e.scrollLeft = 200; });
      await page.waitForTimeout(100);
      await page.screenshot({ path: `${out}/${label}-${hash}.png` });
      const cardLocator = page.locator(".agents-task-card").filter({ hasText: "Task #50" });
      if (await cardLocator.count()) {
        await cardLocator.first().scrollIntoViewIfNeeded();
        await cardLocator.first().screenshot({ path: `${out}/task-card-${label}.png` });
      }
    }
    await page.close();
  }));
} finally {
  await browser?.close();
  await server.close();
}
process.exitCode = failed ? 1 : 0;
