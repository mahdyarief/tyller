import { pause } from "./scenarioRun";
import type { ScenarioRun } from "./scenarioRun";

/** Idle-wakeup probes: take away one suspected source of page-driven display refreshes. */
const IDLE_PROBE_CSS: Record<string, string> = {
  selection:
    "textarea[aria-label='Terminal input']::selection { background: transparent !important; color: transparent !important; }",
  "caret-transparent":
    "textarea, input { caret-color: transparent !important; }",
  "caret-animation-manual":
    "textarea, input { caret-animation: manual !important; }",
  "zero-size":
    "textarea[aria-label='Terminal input'] { width: 0 !important; height: 0 !important; padding: 0 !important; border: 0 !important; }",
  clip: "textarea[aria-label='Terminal input'] { clip-path: inset(50%) !important; }",
  "display-contents":
    "textarea[aria-label='Terminal input'] { contain: strict !important; content-visibility: hidden !important; }",
};

function applyIdleProbe(probe: string | undefined): void {
  if (probe === "blur") (document.activeElement as HTMLElement | null)?.blur();
  if (probe === "selection") {
    const el = document.activeElement;
    if (el instanceof HTMLTextAreaElement) {
      el.value = "\u00a0";
      el.setSelectionRange(0, 1);
    }
  }
  if (probe === "selection-nofocus-div") {
    const div = document.createElement("div");
    div.tabIndex = -1;
    document.body.append(div);
    div.focus({ preventScroll: true });
  }
  if (probe === "readonly") {
    for (const input of document.querySelectorAll<HTMLTextAreaElement>(
      "textarea",
    ))
      input.readOnly = true;
  }
  const css = probe ? IDLE_PROBE_CSS[probe] : undefined;
  if (css) {
    const style = document.createElement("style");
    style.textContent = css;
    document.head.append(style);
  }
}

export async function idleScenario(run: ScenarioRun): Promise<void> {
  const durationS = run.scenario.durationS ?? 30;
  const warmupS = run.scenario.warmupS ?? 5;
  await run.booted();
  applyIdleProbe(run.scenario.probe);
  await pause(warmupS * 1000);
  await run.sync("setup-complete");
  await run.sync("measure-start", { durationS });
  const start = performance.now();
  await run.ticks(durationS, run.scenario.tickS);
  await run.sync("measure-end", { elapsedMs: performance.now() - start });
  await run.collectGarbage();
}

/** What a dev server prints: a line every 3 s, a burst of module transforms every 30 s. */
const DEV_SERVER =
  'i=0; while true; do i=$((i+1)); echo "[dev] $(date +%T) page reload /web/src/app/App.tsx"; if [ $((i%10)) = 0 ]; then for j in $(seq 1 30); do echo "  transform web/src/features/m$j.tsx"; done; fi; sleep 3; done';

/** Clicks explorer rows (by path suffix, shortest first) to expand them; absent rows are skipped. */
async function expandExplorer(run: ScenarioRun, suffixes: string[]) {
  const expanded: string[] = [];
  for (const suffix of suffixes) {
    const find = () =>
      [
        ...document.querySelectorAll<HTMLElement>(
          `[data-fs-path$="/${suffix}"]`,
        ),
      ].sort(
        (a, b) =>
          (a.dataset.fsPath ?? "").length - (b.dataset.fsPath ?? "").length,
      )[0];
    try {
      await run.waitFor(() => find() !== undefined, suffix, 8000);
    } catch {
      continue;
    }
    find()?.click();
    expanded.push(suffix);
    await pause(400);
  }
  return expanded;
}

/**
 * The reported condition: the explorer on a workspace directory (git decorations on), a dev
 * server in the active terminal and two more shells, while `scripts/app-lab/fs-churn.mjs` (started
 * by the orchestrator after `measure-start`, stopped after `measure-end`) edits files and writes
 * builds into directories the explorer watches. Sampled every `tickS`, then a full collection.
 */
export async function fsChurnScenario(run: ScenarioRun): Promise<void> {
  const { scenario } = run;
  const durationS = scenario.durationS ?? 600;
  const warmupS = scenario.warmupS ?? 5;
  const first = await run.booted();
  await run.sessionReady(first.leafId);
  run.write(first.leafId, `${DEV_SERVER}\r`);
  for (let i = 0; i < 2; i++) await run.newShellTab();
  await run.select(first.tabId);
  const expanded = await expandExplorer(run, [
    "src-tauri",
    "src-tauri/src",
    ...(scenario.fsSourceDirs ?? [
      "web",
      "web/src",
      "web/src/features",
      "web/src/features/explorer",
    ]),
  ]);
  await pause(warmupS * 1000);
  await run.sync("setup-complete", { expanded });
  await run.sync("measure-start", { durationS, churn: true });
  const start = performance.now();
  await run.ticks(durationS, scenario.tickS ?? 30);
  await run.sync("measure-end", { elapsedMs: performance.now() - start });
  await run.collectGarbage();
}
