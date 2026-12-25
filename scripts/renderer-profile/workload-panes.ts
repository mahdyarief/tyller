import { WebGpuTerminalSurface } from "@/features/terminal/ghostty/gpu/WebGpuTerminalSurface";
import { InkAgent, driverStats } from "./ink-agent";
import { canvasStats } from "./workload-instrumentation";
import {
  type LabContext,
  type Pane,
  type Run,
  native,
  webGpuTerminalRuntimeDiagnostics,
  windowPresentationDiagnostics,
} from "./workload-types";

// ---------------------------------------------------------------------------------------------
// Pane construction
// ---------------------------------------------------------------------------------------------

async function createPane(
  context: LabContext,
  container: HTMLElement,
  leafId: number,
  group: number,
  visible: boolean,
  focused: boolean,
  cursorBlink: boolean,
  fail: (error: unknown) => void,
): Promise<Pane> {
  const model = await context.core.createModel({
    leafId,
    cols: 120,
    rows: 40,
    config: { scrollbackLimit: 2000 },
  });
  const surface = await WebGpuTerminalSurface.create({
    model,
    metrics: context.metrics,
    theme: context.theme,
    cursorBlink,
    cursorStyle: "block",
    onResize: () => {},
    onError: fail,
  });
  const timing = { calls: 0, milliseconds: 0 };
  // Time the per-pane work of a frame: what the surface uploads (the window canvas draws all panes).
  const prepare = surface.prepareFrame.bind(surface);
  surface.prepareFrame = (...args) => {
    const start = performance.now();
    try {
      return prepare(...args);
    } finally {
      timing.calls++;
      timing.milliseconds += performance.now() - start;
    }
  };
  surface.attach(container);
  surface.setFocused(focused);
  surface.setVisible(visible);
  return { model, surface, timing, group };
}

function createGroup(host: HTMLElement, columns: number): HTMLElement {
  const group = document.createElement("div");
  group.style.cssText = `position:absolute;inset:0;display:grid;grid-template-columns:repeat(${columns},1fr);grid-template-rows:repeat(${columns},1fr)`;
  host.append(group);
  return group;
}

function createCell(group: HTMLElement): HTMLElement {
  const cell = document.createElement("div");
  cell.style.position = "relative";
  group.append(cell);
  return cell;
}

/** Same two-tab layout as the default workload: tab 0 visible, tab 1 retained but hidden. */
export async function buildTabs(context: LabContext, cursorBlink: boolean, fail: (e: unknown) => void) {
  const panes: Pane[] = [];
  const columns = context.paneCount === 4 ? 2 : 1;
  const groups = [createGroup(context.host, columns), createGroup(context.host, columns)];
  for (let index = 0; index < 2 * context.paneCount; index++) {
    const group = Math.floor(index / context.paneCount);
    panes.push(
      await createPane(
        context,
        createCell(groups[group]),
        index + 1,
        group,
        group === 0,
        group === 0 && index % context.paneCount === 0,
        cursorBlink,
        fail,
      ),
    );
  }
  return panes;
}


/** K visible panes in one grid plus H retained models whose surfaces are hidden. */
export async function buildAgents(
  context: LabContext,
  hidden: number,
  cursorBlink: boolean,
  fail: (e: unknown) => void,
) {
  const panes: Pane[] = [];
  const columns = context.paneCount === 4 ? 2 : 1;
  const visibleGroup = createGroup(context.host, columns);
  const hiddenGroup = createGroup(context.host, 1);
  for (let index = 0; index < context.paneCount; index++)
    panes.push(
      await createPane(
        context,
        createCell(visibleGroup),
        index + 1,
        0,
        true,
        index === 0,
        cursorBlink,
        fail,
      ),
    );
  for (let index = 0; index < hidden; index++)
    panes.push(
      await createPane(
        context,
        createCell(hiddenGroup),
        context.paneCount + index + 1,
        1,
        false,
        false,
        cursorBlink,
        fail,
      ),
    );
  return panes;
}


/** Tab 0: one full-size pane. Tab 1: four panes in a 2x2 grid. Switching reshapes every canvas. */
export async function buildMixedTabs(
  context: LabContext,
  cursorBlink: boolean,
  fail: (e: unknown) => void,
) {
  const panes: Pane[] = [];
  const single = createGroup(context.host, 1);
  const grid = createGroup(context.host, 2);
  panes.push(
    await createPane(context, createCell(single), 1, 0, true, true, cursorBlink, fail),
  );
  for (let index = 0; index < 4; index++)
    panes.push(
      await createPane(context, createCell(grid), index + 2, 1, false, index === 0, cursorBlink, fail),
    );
  return panes;
}

// ---------------------------------------------------------------------------------------------
// Event payload
// ---------------------------------------------------------------------------------------------
function describe(run: Run, extra: object = {}) {
  const gpu = webGpuTerminalRuntimeDiagnostics();
  return {
    at: Date.now(),
    perf: performance.now(),
    dpr: devicePixelRatio,
    geometry: [innerWidth, innerHeight],
    paneCount: run.context.paneCount,
    visibility: document.visibilityState,
    hasFocus: document.hasFocus(),
    core: run.context.core.diagnostics(),
    gpu,
    surfaces: run.panes.map((pane) => pane.surface.diagnostics()),
    renderTiming: run.panes.map((pane) => pane.timing),
    presentation: windowPresentationDiagnostics(),
    canvases: { ...canvasStats, domCanvases: document.querySelectorAll("canvas").length },
    driver: { ...driverStats },
    heartbeats: run.heartbeats,
    ...extra,
  };
}

export async function sync(run: Run, phase: string, extra: object = {}) {
  const id = ++run.syncId;
  await native("sync", { id, event: JSON.stringify({ phase, ...describe(run, extra) }) });
}

export function startHeartbeat(run: Run, intervalMs: number): () => void {
  const beat = () =>
    run.heartbeats.push({
      at: Date.now(),
      visibility: document.visibilityState,
      hasFocus: document.hasFocus(),
      windowFocused: webGpuTerminalRuntimeDiagnostics()?.windowFocused ?? null,
      suspendedVisibleSurfaces: run.panes.filter((pane) => {
        const stats = pane.surface.diagnostics();
        return stats.visible && stats.documentSuspended;
      }).length,
    });
  beat();
  const timer = setInterval(beat, intervalMs);
  return () => clearInterval(timer);
}

export function startAgents(run: Run, spinnerMs: number, tokenMs: number): void {
  run.agents = run.panes.map((pane, index) => new InkAgent(pane.model, index + 1));
  run.agents.forEach((agent, index) => {
    // Spread phases so agents do not render in lockstep, like independent sessions.
    agent.start(spinnerMs, tokenMs, (index * spinnerMs) / Math.max(1, run.agents.length));
  });
}

export const stopAgents = (run: Run) => {
  for (const agent of run.agents) agent.stop();
};
