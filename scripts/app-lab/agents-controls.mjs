#!/usr/bin/env node
// Measures the real Agents panel (Tasks and Coordinator pages) and the
// ApprovalBar in a real Chromium with a fine and a coarse pointer at 1440 and
// 390 px. The fixture mounts the panel components with the app stylesheet and a
// stand-in send, with tasks in all six statuses, an approval and a running
// worker.

import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { chromium } from "playwright";
import { createServer } from "vite";

const ROOT = resolve(import.meta.dirname, "../..");
const WEB = resolve(ROOT, "web");
const ALLOWED = [
  WEB,
  ROOT,
  realpathSync(resolve(WEB, "node_modules")),
  ...(existsSync(resolve(WEB, "../node_modules"))
    ? [realpathSync(resolve(WEB, "../node_modules"))]
    : []),
];
const OUT_ARG = process.argv.find((arg) => arg.startsWith("--out="));
const OUT = OUT_ARG ? resolve(OUT_ARG.slice("--out=".length)) : null;

const FIXTURE_ID = resolve(WEB, "src/__agents_controls_fixture.tsx");
const FIXTURE_CODE = `
import { render } from "@solidjs/web";
import WorkerPanel from "@/features/orchestration/WorkerPanel";
import ApprovalBar from "@/features/orchestration/ApprovalBar";
import "@/app/styles/globals.css";
import "@/features/orchestration/panelControls.css";

const now = Date.now();
const coordinatorState = {
  state: "running",
  name: "Codex",
  provider: "codex",
  tabId: 5,
  startedAt: now - 16 * 60_000,
  canStop: true,
};
const runQuestion = {
  runId: "rq",
  tabName: "tests",
  title: "Add import tests",
  status: "question",
  revision: 1,
  canTakeover: false,
  provider: "codex",
  report: "keep the old CSV format too?",
  startedAt: now - 4 * 60_000,
};
const runActive = {
  runId: "rr",
  tabName: "backend",
  title: "Fix CSV import so that empty lines do not stop it",
  status: "running",
  revision: 2,
  canTakeover: true,
  canReturn: true,
  canStop: true,
  canSend: true,
  tabId: 8,
  provider: "claude",
  artifact: "src/report.md",
  report: "Parser done: empty lines are skipped. Now the error texts.",
  startedAt: now - 24 * 60_000,
};
const runDone = {
  runId: "rw",
  tabName: "export",
  title: "Check the export format",
  status: "complete",
  revision: 1,
  canTakeover: false,
  canSend: false,
  provider: "codex",
  report: "Checked the export format.",
  startedAt: now - 9 * 60_000,
  updatedAt: now - 2 * 60_000,
};
const tasks = [
  {
    id: 1, title: "Add import tests", status: "needs_you", stored: "in_progress",
    note: "", setBy: "tyller", revision: 2, runs: ["rq"], reason: "question",
    createdAt: now - 20 * 60_000, updatedAt: now - 4 * 60_000,
  },
  {
    id: 2, title: "Update the user guide", status: "needs_you", stored: "planned",
    note: "", setBy: "tyller", revision: 2, runs: [], reason: "approval",
    createdAt: now - 15 * 60_000, updatedAt: now - 3 * 60_000,
  },
  {
    id: 3, title: "Fix CSV import so that empty lines do not stop it",
    status: "in_progress", stored: "in_progress", note: "", setBy: "agent",
    revision: 3, runs: ["rr"], createdAt: now - 25 * 60_000, updatedAt: now - 1 * 60_000,
  },
  {
    id: 4, title: "Check the export format", status: "waiting", stored: "waiting",
    note: "Reported, coordinator checks it", setBy: "tyller", revision: 2,
    runs: ["rw"], createdAt: now - 12 * 60_000, updatedAt: now - 2 * 60_000,
  },
  {
    id: 5, title: "Write the change note", status: "planned", stored: "planned",
    note: "", setBy: "agent", revision: 1, runs: [],
    createdAt: now - 5 * 60_000, updatedAt: now - 5 * 60_000,
  },
  {
    id: 6, title: "Ship the release", status: "done", stored: "done", note: "Done",
    setBy: "agent", revision: 2, runs: [], createdAt: now - 40 * 60_000,
    updatedAt: now - 30 * 60_000,
  },
  {
    id: 7, title: "Old experiment", status: "canceled", stored: "canceled",
    note: "Canceled", setBy: "person", revision: 2, runs: [],
    createdAt: now - 50 * 60_000, updatedAt: now - 45 * 60_000,
  },
];
const runs = [runQuestion, runActive, runDone];
const proposals = [
  {
    id: "p1",
    member: {
      provider: "claude",
      tabName: "docs",
      title: "Update the user guide",
      brief: "Update the guide.\\nMention the new flags.",
      command: "claude --full",
      task: 2,
    },
  },
];
const result = {
  runs,
  tasks,
  finished: [],
  proposals,
  coordinatorState,
  canStart: true,
  canManage: true,
  canSetStatus: true,
  canClear: true,
  approval: "ask",
  canSetApproval: true,
  canAllow: true,
  allowed: { atOnce: 3, total: 10, used: 0, providers: ["claude", "codex"] },
};
const send = async (request) => {
  if (request.kind === "list") return result;
  return { runs };
};
const root = document.getElementById("root");
render(
  () => (
    <div
      id="panel"
      class="agents-ui flex min-w-0 flex-col gap-3"
      style="width:360px;max-width:100%;margin:15px;font-family:'JetBrains Mono',monospace"
    >
      <WorkerPanel
        spaceId="A"
        name="Space 2"
        activationEpoch={1}
        bootId="fixture"
        enabled={true}
        send={send}
        focus={() => {}}
        close={() => {}}
      />
      <ApprovalBar
        spaceId="A"
        name="Space 2"
        activationEpoch={1}
        bootId="fixture"
        enabled={true}
        send={send}
        focus={() => {}}
      />
    </div>
  ),
  root,
);
window.__fixtureReady = true;
`;

const fixture = `<!doctype html>
<html class="dark">
<head>
<meta charset="utf-8">
<title>Agents controls</title>
<style>
*,*::before,*::after{transition:none!important;animation:none!important}
body{margin:0;background:var(--background);color:var(--foreground)}
</style>
</head>
<body class="bg-background text-foreground">
<div class="rounded-md" data-style-reference style="display:none"></div>
<div id="root"></div>
<script type="module" src="/__agents-fixture.tsx"></script>
</body>
</html>`;

const plugin = {
  name: "agents-controls-fixture",
  resolveId(id) {
    if (id === "/__agents-fixture.tsx")
      return FIXTURE_ID;
    return null;
  },
  load(id) {
    if (id === FIXTURE_ID) return FIXTURE_CODE;
    return null;
  },
  configureServer(server) {
    server.middlewares.use((req, res, next) => {
      if (req.url?.split("?")[0] === "/__agents-controls.html") {
        res.setHeader("content-type", "text/html; charset=utf-8");
        res.end(fixture);
      } else next();
    });
  },
};

async function measure(page) {
  return page.evaluate(() => {
    const CONTROL =
      '.agents-ui button[data-slot="button"], .agents-ui [role="tab"], .agents-ui button[data-slot="select-trigger"], .agents-ui input:not([type="checkbox"]):not([type="radio"]), .agents-ui summary, .agents-ui label:has(> input[type="checkbox"])';
    const panel = document.querySelector(".agents-ui");
    const ref = document.querySelector("[data-style-reference]");
    const children = [...panel.querySelectorAll(CONTROL)].filter((el) => {
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    });
    const issues = [];

    const round = (n) => Math.round(n * 100) / 100;
    const label = (el) =>
      `${el.tagName.toLowerCase()}${el.getAttribute("data-slot") ? `[${el.getAttribute("data-slot")}]` : ""} "${(el.getAttribute("aria-label") || el.textContent || "").trim().slice(0, 24)}"`;

    function pseudoBox(el) {
      const cs = getComputedStyle(el, "::after");
      if (!cs || cs.content === "none" || cs.content === "normal") return null;
      const er = el.getBoundingClientRect();
      const ec = getComputedStyle(el);
      const padLeft = er.left + parseFloat(ec.borderLeftWidth);
      const padTop = er.top + parseFloat(ec.borderTopWidth);
      const cbW = el.clientWidth;
      const cbH = el.clientHeight;
      const resolve = (v, size) =>
        String(v).endsWith("%") ? (parseFloat(v) / 100) * size : parseFloat(v);
      const width = parseFloat(cs.width);
      const height = parseFloat(cs.height);
      const m = new DOMMatrixReadOnly(cs.transform || "none");
      const x = padLeft + resolve(cs.left, cbW) + m.m41;
      const y = padTop + resolve(cs.top, cbH) + m.m42;
      return { left: x, top: y, right: x + width, bottom: y + height, width, height };
    }

    const ctrl = children.map((el) => {
      const r = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      const tag = el.tagName.toLowerCase();
      const isField =
        tag === "input" && !["checkbox", "radio"].includes(el.type);
      const visibleHeight = isField
        ? r.height - parseFloat(cs.borderTopWidth) - parseFloat(cs.borderBottomWidth)
        : r.height;
      const isIcon =
        tag === "button" &&
        (el.getAttribute("data-size")?.startsWith("icon") ||
          (el.children.length === 1 && el.firstElementChild?.tagName.toLowerCase() === "svg"));
      const isControl = tag === "button" || el.getAttribute("role") === "tab";
      return {
        el,
        name: label(el),
        tag,
        isField,
        isIcon,
        isControl,
        rect: { left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height },
        visibleHeight,
        fontSize: parseFloat(cs.fontSize),
        lineHeight: cs.lineHeight,
        paddingLeft: parseFloat(cs.paddingLeft),
        paddingRight: parseFloat(cs.paddingRight),
        radius: cs.borderTopLeftRadius,
        borderTop: parseFloat(cs.borderTopWidth),
        borderBottom: parseFloat(cs.borderBottomWidth),
        marginTop: parseFloat(cs.marginTop),
        marginBottom: parseFloat(cs.marginBottom),
        backgroundClip: cs.backgroundClip,
        boxShadow: cs.boxShadow,
        pseudo: pseudoBox(el),
      };
    });

    const refRadius = ref ? getComputedStyle(ref).borderTopLeftRadius : null;

    for (const c of ctrl) {
      if (Math.abs(c.visibleHeight - 28) > 0.5) {
        issues.push(`${c.name}: visible height ${round(c.visibleHeight)} px, expected 28`);
      }
      if (Math.abs(c.fontSize - 12) > 0.1) {
        issues.push(`${c.name}: font size ${round(c.fontSize)} px, expected 12`);
      }
      if (c.isField) {
        if (!(c.borderTop >= 8 && c.borderBottom >= 8)) {
          issues.push(`${c.name}: transparent border ${c.borderTop}/${c.borderBottom} px, expected 8 above and below`);
        }
        if (!(c.marginTop <= -8 && c.marginBottom <= -8)) {
          issues.push(`${c.name}: margin ${c.marginTop}/${c.marginBottom} px, expected -8`);
        }
        if (c.backgroundClip !== "padding-box") {
          issues.push(`${c.name}: background-clip ${c.backgroundClip}, expected padding-box`);
        }
        if (!c.boxShadow.includes("inset")) {
          issues.push(`${c.name}: no inset line shadow`);
        }
        if (c.pseudo) {
          issues.push(`${c.name}: input must not have a ::after`);
        }
      } else if (c.isControl) {
        if (c.isIcon) {
          if (Math.abs(c.paddingLeft) > 0.5 || Math.abs(c.paddingRight) > 0.5) {
            issues.push(`${c.name}: icon side padding ${c.paddingLeft}/${c.paddingRight} px, expected 0`);
          }
        } else if (Math.abs(c.paddingLeft - 10) > 0.5 || Math.abs(c.paddingRight - 10) > 0.5) {
          issues.push(`${c.name}: side padding ${c.paddingLeft}/${c.paddingRight} px, expected 10`);
        }
        if (refRadius && c.radius !== refRadius) {
          issues.push(`${c.name}: radius ${c.radius}, expected rounded-md ${refRadius}`);
        }
      }
    }

    const labelsToWrap = [...panel.querySelectorAll(':scope :is(span, strong)[class~="flex-1"][class~="truncate"]')]
      .filter((el) => !el.closest("button"));
    for (const el of labelsToWrap) {
      const cs = getComputedStyle(el);
      if (cs.whiteSpace !== "normal") {
        issues.push(`label "${el.textContent.trim().slice(0, 24)}" still truncates (white-space ${cs.whiteSpace})`);
      }
      if (el.scrollWidth > el.clientWidth + 1) {
        issues.push(`label "${el.textContent.trim().slice(0, 24)}" is cut off sideways`);
      }
    }

    // Task row spacing: title, worker line and note share one x; the note sits
    // about 4 px below the worker line (at most 8); rows use space, not lines.
    const taskRows = [...panel.querySelectorAll("article[data-task-id]")];
    for (const article of taskRows) {
      const title = article.querySelector("[data-task-title]");
      const meta = article.querySelector("[data-task-meta]");
      const note = article.querySelector("[data-task-note]");
      if (title && meta && note) {
        const tx = title.getBoundingClientRect().left;
        const mx = meta.getBoundingClientRect().left;
        const nx = note.getBoundingClientRect().left;
        const spread = Math.max(tx, mx, nx) - Math.min(tx, mx, nx);
        if (spread > 1.01) {
          issues.push(
            `task row note x ${round(nx)} vs title ${round(tx)} and worker line ${round(mx)}: expected within 1 px`,
          );
        }
        const gap =
          note.getBoundingClientRect().top - meta.getBoundingClientRect().bottom;
        if (gap > 8.5) {
          issues.push(
            `task row note gap above ${round(gap)} px, expected at most 8`,
          );
        }
        if (gap < -0.5) {
          issues.push(`task row note overlaps the worker line (${round(gap)} px)`);
        }
      }
      const borderBottom = parseFloat(getComputedStyle(article).borderBottomWidth);
      if (borderBottom > 0.5) {
        issues.push(
          `task row has a bottom line (${round(borderBottom)} px); rows should be separated by space`,
        );
      }
    }
    const groupHeaders = [...panel.querySelectorAll('[role="list"] h3')];
    for (const header of groupHeaders) {
      const borderBottom = parseFloat(
        getComputedStyle(header).borderBottomWidth,
      );
      if (!(borderBottom >= 0.5)) {
        issues.push(
          `group header "${header.textContent?.trim().slice(0, 20)}" has no line under it (${round(borderBottom)} px)`,
        );
      }
    }

    // Primary buttons must keep the mockup's visible fill. The old hand-written
    // page omitted bg-primary from its class strings; the real Button has it.
    const primaries = [
      ...panel.querySelectorAll('button[data-slot="button"][data-variant="default"]'),
    ].filter((el) => {
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    });
    for (const el of primaries) {
      const cs = getComputedStyle(el);
      const bg = cs.backgroundColor;
      const transparent =
        !bg ||
        bg === "transparent" ||
        bg === "rgba(0, 0, 0, 0)" ||
        /rgba\([^)]*,\s*0\)$/.test(bg);
      if (transparent) {
        issues.push(`primary ${label(el)} has no visible background (${bg})`);
      }
    }

    if (panel.scrollWidth > panel.clientWidth + 1) {
      issues.push(`panel overflows sideways: ${panel.scrollWidth} > ${panel.clientWidth}`);
    }

    const coarse = matchMedia("(pointer: coarse)").matches;
    if (coarse) {
      for (const c of ctrl) {
        const boxes = [c.rect];
        if (c.pseudo) boxes.push(c.pseudo);
        c.touch = {
          left: Math.min(...boxes.map((b) => b.left)),
          top: Math.min(...boxes.map((b) => b.top)),
          right: Math.max(...boxes.map((b) => b.right)),
          bottom: Math.max(...boxes.map((b) => b.bottom)),
        };
        c.touch.width = c.touch.right - c.touch.left;
        c.touch.height = c.touch.bottom - c.touch.top;
        if (c.touch.width < 43.5 || c.touch.height < 43.5) {
          issues.push(`${c.name}: touch area ${round(c.touch.width)} x ${round(c.touch.height)} px, expected at least 44 x 44`);
        }
        if (!c.pseudo && c.tag !== "label" && !c.isField) {
          issues.push(`${c.name}: no ::after touch area`);
        }
      }
      for (let i = 0; i < ctrl.length; i++) {
        for (let j = i + 1; j < ctrl.length; j++) {
          const a = ctrl[i];
          const b = ctrl[j];
          const overlapW = Math.min(a.touch.right, b.touch.right) - Math.max(a.touch.left, b.touch.left);
          const overlapH = Math.min(a.touch.bottom, b.touch.bottom) - Math.max(a.touch.top, b.touch.top);
          if (overlapW > 0.5 && overlapH > 0.5) {
            issues.push(`touch areas overlap: ${a.name} and ${b.name} (${round(overlapW)} x ${round(overlapH)})`);
          }
        }
      }
    }

    return {
      pointer: coarse ? "coarse" : "fine",
      count: ctrl.length,
      primaries: primaries.length,
      visibleHeights: [...new Set(ctrl.map((c) => round(c.visibleHeight)))],
      fontSizes: [...new Set(ctrl.map((c) => round(c.fontSize)))],
      issues: [...new Set(issues)],
    };
  });
}

/** The panel is one page: "tasks" as it opens with the closed tasks, then with the coordinator settings. */
async function view(page, name) {
  if (await page.locator(".agents-ui").getByRole("tab").count())
    throw new Error("the panel has tabs again");
  const show = page.getByRole("button", { name: "Show", exact: true });
  if (await show.count()) await show.click();
  if (name === "coordinator") {
    const settings = page.getByRole("group", { name: "Coordinator settings" });
    if (!(await settings.count())) {
      await page.getByRole("button", { name: "More: coordinator" }).click();
      await page.getByRole("menuitem", { name: "Coordinator settings" }).click();
      await settings.waitFor();
    }
  }
  await page.waitForTimeout(60);
}

// Its own cache: the one in node_modules is shared with other checkouts.
const CACHE = mkdtempSync(resolve(process.env.REACH_TMP || resolve(homedir(), "tmp"), "agents-controls-vite-"));
const server = await createServer({
  configFile: resolve(WEB, "vite.config.ts"),
  root: WEB,
  cacheDir: CACHE,
  logLevel: "silent",
  plugins: [plugin],
  server: {
    host: "127.0.0.1",
    port: 0,
    strictPort: false,
    hmr: false,
    fs: { allow: ALLOWED },
  },
});
await server.listen();
const address = server.httpServer.address();
const port = typeof address === "object" && address ? address.port : null;
if (!port || [1420, 1421, 7681, 8681].includes(port)) {
  await server.close();
  throw new Error(`refusing to use port ${port}`);
}
const url = `http://127.0.0.1:${port}/__agents-controls.html`;

if (OUT) mkdirSync(OUT, { recursive: true });

let failed = false;
const browser = await chromium.launch({ headless: true });
try {
  const cases = [
    { width: 1440, coarse: false },
    { width: 1440, coarse: true },
    { width: 390, coarse: false },
    { width: 390, coarse: true },
  ];
  for (const c of cases) {
    const context = await browser.newContext({
      viewport: { width: c.width, height: 1400 },
      hasTouch: c.coarse,
      deviceScaleFactor: 1.25,
    });
    const page = await context.newPage();
    page.on("pageerror", (e) => {
      failed = true;
      console.log(`[${c.coarse ? "coarse" : "fine"} ${c.width}] page error: ${e.message}`);
    });
    page.on("console", (m) => {
      if (m.type() === "error") console.log(`[console] ${m.text().slice(0, 400)}`);
    });
    page.on("response", (r) => {
      if (r.status() >= 400) {
        console.log(`[http ${r.status()}] ${r.url()}`);
        void r.text().then((t) => console.log(t.slice(0, 800))).catch(() => {});
      }
    });
    await page.goto(url);
    await page.waitForFunction(() => window.__fixtureReady === true);
    await page.waitForFunction(
      () => {
        const el = document.querySelector("[data-style-reference]");
        return el && getComputedStyle(el).borderTopLeftRadius !== "0px";
      },
      undefined,
      { timeout: 15000 },
    );
    const results = [];
    for (const name of ["tasks", "coordinator"]) {
      await view(page, name);
      const result = await measure(page);
      results.push({ name, ...result });
      const expectedPointer = c.coarse ? "coarse" : "fine";
      const prefix = `[${name} ${result.pointer} ${c.width} dpr 1.25]`;
      console.log(
        `${prefix} ${result.count} controls, ${result.primaries} primary; heights ${result.visibleHeights.join(",")}; fonts ${result.fontSizes.join(",")}; ${result.issues.length} issue(s)`,
      );
      if (result.pointer !== expectedPointer) {
        failed = true;
        console.log(`${prefix} emulated pointer is ${result.pointer}, expected ${expectedPointer}`);
      }
      for (const issue of result.issues) console.log(`${prefix} ${issue}`);
      if (result.issues.length) failed = true;
    }
    if (OUT) {
      const result = results[0];
      await view(page, "tasks");
      await page.locator("#panel").screenshot({ path: resolve(OUT, `${result.pointer}-${c.width}-tasks.png`) });
      await page
        .getByRole("button", {
          name: /Status: In progress\. Change status of Fix CSV import/,
        })
        .click();
      await page.getByRole("menu").waitFor();
      await page.locator("#panel").screenshot({ path: resolve(OUT, `${result.pointer}-${c.width}-tasks-menu.png`) });
      await page.keyboard.press("Escape");
      await view(page, "coordinator");
      await page.locator("#panel").screenshot({ path: resolve(OUT, `${result.pointer}-${c.width}-coordinator.png`) });
    }
    await context.close();
  }
} finally {
  await browser.close();
  await server.close();
  rmSync(CACHE, { recursive: true, force: true });
}

if (failed) {
  console.log("FAIL");
  process.exit(1);
}
console.log("PASS");
