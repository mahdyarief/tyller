// Named workloads for the isolated renderer lab. The legacy default workload stays in lab.ts.
//
// Timeline model: the page owns the workload. Whenever the orchestrator must sample the host
// and WebKit helpers, the page awaits `sync()`, which prints the event (with page and native
// state) and resumes only after run.py has finished sampling. Window actions (order out, cover,
// miniaturize, move) are requested from the native host through `native()`.
//
// Output is fed through the same GhosttyTerminalModelApi.write() the default workload uses; no
// PTY, shell, Tauri IPC or React is involved.
import { canvasProbe } from "./canvas-probe";
import { attemptGc, installCanvasInstrumentation } from "./workload-instrumentation";
import {
  buildAgents,
  buildMixedTabs,
  buildTabs,
  startAgents,
  startHeartbeat,
  stopAgents,
  sync,
} from "./workload-panes";
import {
  type GcKind,
  type LabContext,
  type Run,
  native,
  number,
  pause,
  windowPresentationDiagnostics,
} from "./workload-types";

export type { LabContext };

// ---------------------------------------------------------------------------------------------
// Workloads
// ---------------------------------------------------------------------------------------------

async function occlusion(run: Run) {
  const { params } = run.context;
  const mode = params.get("mode") ?? "orderout";
  const cycles = number(params, "cycles", 40);
  const hiddenMs = number(params, "hiddenMs", 3000);
  const visibleMs = number(params, "visibleMs", 2000);
  const gcKind = (params.get("gc") ?? "none") as GcKind;
  const gcWhen = params.get("gcWhen") ?? "end";
  const sampleHidden = params.get("sampleHidden") !== "0";
  await native("show", { mode: "orderout" }); // ensure the window is key and active
  startAgents(run, 250, 500);
  await pause(3000);
  await sync(run, "setup", { mode, cycles, hiddenMs, visibleMs, gcKind, gcWhen, sampleHidden });
  await pause(2000);
  await sync(run, "baseline", { cycle: 0 });
  for (let cycle = 1; cycle <= cycles; cycle++) {
    const reclaimsBefore = windowPresentationDiagnostics().reclamations ?? 0;
    const hide = await native("hide", { mode });
    await native("sleep", { ms: hiddenMs });
    let gc = null;
    if (gcKind !== "none" && (gcWhen === "cycle" || gcWhen === "both"))
      gc = await attemptGc(gcKind, 500);
    const reclaimed = () => (windowPresentationDiagnostics().reclamations ?? 0) - reclaimsBefore;
    let hiddenDiag = null;
    if (sampleHidden) {
      // Sampling keeps the window hidden for as long as the orchestrator takes (footprint and
      // vmmap calls), so the effective hold is hiddenMs plus that time.
      await sync(run, `cycle-${cycle}-hidden`, {
        cycle,
        step: "hidden",
        hide,
        gc,
        reclaimedThisCycle: reclaimed(),
      });
    } else {
      // Control without a hidden sample: the hold really is hiddenMs.
      hiddenDiag = { visibility: document.visibilityState, reclaimedAtHoldEnd: reclaimed() };
    }
    const show = await native("show", { mode });
    await pause(visibleMs);
    await sync(run, `cycle-${cycle}-visible`, {
      cycle,
      step: "visible",
      show,
      ...(sampleHidden ? {} : { hide, hiddenDiag, reclaimedThisCycle: reclaimed() }),
    });
  }
  await sync(run, "cycles-complete");
  await pause(10_000);
  await sync(run, "end+10s");
  await pause(20_000);
  await sync(run, "end+30s");
  if (gcKind !== "none" && (gcWhen === "end" || gcWhen === "both")) {
    const gc = await attemptGc(gcKind, 1500);
    await sync(run, "post-gc+2s", { gc });
    await pause(8000);
    await sync(run, "post-gc+10s");
    await pause(20_000);
    await sync(run, "post-gc+30s");
  }
}

/**
 * Alternates between a one-pane tab and a four-pane tab, dwelling on each longer than the old
 * two second idle-canvas deadline, so every return needs canvases that an expiring pool would
 * have destroyed. Footprint is sampled after each full round trip.
 */
async function tabs(run: Run) {
  const { params } = run.context;
  const cycles = number(params, "cycles", 20);
  const dwellMs = number(params, "dwellMs", 3000);
  // "hide-first": the outgoing tab releases before the incoming one asks for canvases.
  // "show-first": the other way round, which the app hits whenever the tab it switches to comes
  // earlier in the React tree than the one it leaves (effects run in tree order).
  const showFirst = params.get("order") === "show-first";
  const show = (group: number) => {
    const hide = () => {
      for (const pane of run.panes) if (pane.group !== group) pane.surface.setVisible(false);
    };
    const reveal = () => {
      for (const pane of run.panes) if (pane.group === group) pane.surface.setVisible(true);
    };
    if (showFirst) {
      reveal();
      hide();
    } else {
      hide();
      reveal();
    }
  };
  await native("show", { mode: "orderout" }); // ensure the window is key and active
  startAgents(run, 250, 500);
  await pause(3000);
  await sync(run, "setup", { cycles, dwellMs, order: showFirst ? "show-first" : "hide-first" });
  await pause(2000);
  await sync(run, "baseline", { cycle: 0 });
  for (let cycle = 1; cycle <= cycles; cycle++) {
    show(1);
    await pause(dwellMs);
    show(0);
    await pause(dwellMs);
    await sync(run, `cycle-${cycle}-visible`, { cycle, step: "visible" });
  }
  await sync(run, "cycles-complete");
  await pause(10_000);
  await sync(run, "end+10s");
  await pause(20_000);
  await sync(run, "end+30s");
}

async function move(run: Run) {
  const { params } = run.context;
  const steps = number(params, "steps", 200);
  const jumps = number(params, "jumps", 50);
  const stepPoints = number(params, "stepPoints", 3);
  const intervalMs = number(params, "stepIntervalMs", 16);
  const jumpPauseMs = number(params, "jumpPauseMs", 200);
  await native("show", { mode: "orderout" }); // ensure the window is key and active
  startAgents(run, 250, 500);
  await pause(3000);
  await sync(run, "setup", { steps, jumps, stepPoints, intervalMs, jumpPauseMs });
  await pause(2000);
  await sync(run, "baseline");
  const origin = (await native("snapshot")).frame as number[];
  // 200 small steps: out to the right and back, in chunks so memory is sampled while moving.
  const chunk = Math.max(1, Math.floor(steps / 4));
  for (let index = 0; index < 4; index++) {
    const direction = index < 2 ? 1 : -1;
    await native("moveSteps", {
      dx: stepPoints * direction,
      dy: direction,
      count: chunk,
      intervalMs,
    });
    await sync(run, `steps-${(index + 1) * chunk}`, { step: "steps" });
  }
  await pause(1500);
  await sync(run, "steps-settled");
  // Jumps between two fixed positions, pausing between moves like repeated window placement.
  const positions = [
    [origin[0], origin[1]],
    [origin[0] + 300, origin[1] - 120],
  ];
  for (let index = 1; index <= jumps; index++) {
    const [x, y] = positions[index % 2];
    await native("moveTo", { x, y });
    await pause(jumpPauseMs);
    if (index % Math.max(1, Math.floor(jumps / 2)) === 0)
      await sync(run, `jumps-${index}`, { step: "jumps" });
  }
  await native("moveTo", { x: origin[0], y: origin[1] });
  await pause(1500);
  await sync(run, "jumps-settled");
  await pause(10_000);
  await sync(run, "settle+10s");
  await pause(20_000);
  await sync(run, "settle+30s");
}

/**
 * Window drag-resize like a user dragging the bottom-right corner: shrink then grow back, several
 * times, with output streaming and scrollback to reflow. Footprint is sampled after every half.
 */
async function resize(run: Run) {
  const { params } = run.context;
  const cycles = number(params, "cycles", 3);
  const steps = number(params, "steps", 120);
  const stepPoints = number(params, "stepPoints", 4);
  const intervalMs = number(params, "stepIntervalMs", 16);
  const live = (params.get("resizeMode") ?? "live") === "live";
  const scrollbackLines = number(params, "scrollbackLines", 3000);
  await native("show", { mode: "orderout" }); // ensure the window is key and active
  const encoder = new TextEncoder();
  for (const pane of run.panes) {
    let text = "";
    for (let line = 0; line < scrollbackLines; line++) {
      text += `\x1b[3${line % 8}m${String(line).padStart(6, "0")}\x1b[0m lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor ${line}\r\n`;
      if (text.length > 64 * 1024) {
        pane.model.write(encoder.encode(text));
        text = "";
      }
    }
    if (text) pane.model.write(encoder.encode(text));
  }
  startAgents(run, 250, 500);
  await pause(3000);
  await sync(run, "setup", { cycles, steps, stepPoints, intervalMs, live, scrollbackLines });
  await pause(2000);
  await sync(run, "baseline");
  for (let cycle = 1; cycle <= cycles; cycle++) {
    await native("resizeSteps", { dw: -stepPoints, dh: -stepPoints / 2, count: steps, intervalMs, live });
    await sync(run, `shrink-${cycle}`, { cycle });
    await native("resizeSteps", { dw: stepPoints, dh: stepPoints / 2, count: steps, intervalMs, live });
    await sync(run, `grow-${cycle}`, { cycle });
    // Idle terminals present nothing after a drag; this shows what WebKit keeps without frames.
    if (cycle === cycles && params.get("idleAfter") === "1") stopAgents(run);
  }
  await pause(1500);
  await sync(run, "resize-settled");
  await pause(10_000);
  await sync(run, "settle+10s");
  await pause(20_000);
  await sync(run, "settle+30s");
  stopAgents(run);
}

async function agentsOrIdle(run: Run, idle: boolean) {
  const { params } = run.context;
  const duration = number(params, "duration", idle ? 30 : 60) * 1000;
  const warmup = number(params, "warmup", 5) * 1000;
  const tick = number(params, "tick", 0) * 1000;
  const hidden = number(params, "hidden", 8);
  await native("show", { mode: "orderout" }); // ensure the window is key and active
  await pause(3000);
  await sync(run, "setup-complete", { hiddenModels: hidden, idle });
  if (!idle) startAgents(run, 80, 50);
  await pause(warmup);
  run.heartbeats.length = 0;
  const stopHeartbeat = startHeartbeat(run, 5000);
  await sync(run, "measure-start", { durationMs: duration });
  const start = performance.now();
  const end = start + duration;
  let ticks = 0;
  // Optional intermediate samples (footprint calls perturb the target slightly; off by default).
  while (tick > 0 && performance.now() + tick < end) {
    await pause(tick);
    await sync(run, `measure-tick-${++ticks}`);
  }
  await pause(Math.max(0, end - performance.now()));
  stopHeartbeat();
  await sync(run, "measure-end", { elapsedMs: performance.now() - start });
  stopAgents(run);
  await pause(2000);
  await sync(run, "after-stop");
}

export async function runNamedWorkload(name: string, context: LabContext): Promise<void> {
  const failure = (error: unknown) =>
    context.report("error", { error: String(error), stack: (error as Error)?.stack });
  // Instrumentation patches DOM/WebGPU prototypes; run with instrument=0 to confirm it does not
  // change the measured memory behaviour. Off by default for the CPU/energy workloads.
  // Renderer tuning knob (renderers that predate it ignore it): idle canvas parking delay.
  const parkMs = context.params.get("parkMs");
  if (parkMs !== null) localStorage.setItem("tyller:terminal-canvas-park-ms", parkMs);
  const instrument =
    context.params.get("instrument") ??
    (["occlusion", "move", "resize", "canvas", "tabs"].includes(name) ? "1" : "0");
  if (instrument === "1") installCanvasInstrumentation();
  context.report("blank");
  await pause(3000);
  const run: Run = { context, panes: [], agents: [], heartbeats: [], syncId: 0 };
  const blink = context.params.get("blink") !== "0";
  switch (name) {
    case "occlusion":
    case "move":
    case "resize":
      // `--no-gpu` (resize): a control that drags the same window with an empty page, to show what
      // WebKit's live resize costs by itself.
      run.panes =
        name === "resize" && context.params.get("noGpu") === "1"
          ? []
          : await buildTabs(context, blink, failure);
      break;
    case "tabs":
      run.panes = await buildMixedTabs(context, blink, failure);
      break;
    case "agents":
    case "idle":
      run.panes = await buildAgents(context, number(context.params, "hidden", 8), blink, failure);
      break;
    case "canvas":
      break;
    default:
      throw new Error(`Unknown workload ${name}`);
  }
  if (name === "occlusion") await occlusion(run);
  else if (name === "canvas") await canvasProbe(run);
  else if (name === "move") await move(run);
  else if (name === "resize") await resize(run);
  else if (name === "tabs") await tabs(run);
  else await agentsOrIdle(run, name === "idle");
  stopAgents(run);
  context.report("done");
}
