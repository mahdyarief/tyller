const FIXTURE_CODE = `
import { render } from "@solidjs/web";
import WorkerPanel from "@/features/orchestration/WorkerPanel";
import ApprovalBar from "@/features/orchestration/ApprovalBar";
import "@/app/styles/globals.css";
import "@/features/orchestration/panel-controls.css";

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

export function createFixturePlugin(fixtureId) {
  return {
  name: "agents-controls-fixture",
  resolveId(id) {
    if (id === "/__agents-fixture.tsx")
      return fixtureId;
    return null;
  },
  load(id) {
    if (id === fixtureId) return FIXTURE_CODE;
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
}
