import { installSmoothProbe, type SmoothSummary } from "./smoothProbe";
import { pause } from "./scenarioRun";
import type { ScenarioRun } from "./scenarioRun";

/**
 * Tab layout as a string, one letter per tab: s = idle shell, b = idle shell in command-block mode
 * (its pane is shorter: the command bar takes the bottom), a = agent, p = a tab split into two
 * agent panes. "sa" (alias "2"): shell + agent; "saps" (alias "4"): shell, agent, split pair, shell.
 */
function tabKinds(variant: string | undefined): string {
  if (!variant || variant === "2") return "sa";
  if (variant === "4") return "saps";
  if (!/^[sbap]+$/.test(variant))
    throw new Error(`unknown tabs variant ${variant}`);
  return variant;
}

export async function tabsScenario(run: ScenarioRun): Promise<void> {
  const { scenario } = run;
  const kinds = tabKinds(scenario.variant);
  const cycles = scenario.cycles ?? 40;
  const dwellMs = scenario.dwellMs ?? 3000;
  const first = await run.booted();
  run.startValve();
  const order = [first.tabId];
  const leaves: number[][] = [[first.leafId]];
  if (kinds[0] === "a" || kinds[0] === "p") await run.startAgent(first.leafId);
  for (let index = 1; index < kinds.length; index++) {
    const kind = kinds[index];
    if (kind === "s" || kind === "b") {
      const tab = await run.newShellTab(kind === "b");
      order.push(tab.tabId);
      leaves.push([tab.leafId]);
    } else {
      const tab = await run.newAgentTab(
        kind === "p" ? "agent pair" : "agent",
        `--seed ${index + 1}`,
      );
      const group = [tab.leafId];
      if (kind === "p") {
        await run.select(tab.tabId);
        await pause(500);
        const second = await run.app.splitActivePane(tab.tabId, "row");
        if (second === null) throw new Error("split refused");
        await run.startAgent(second, `--seed ${index + 11}`);
        group.push(second);
      }
      order.push(tab.tabId);
      leaves.push(group);
    }
  }
  // The tab shown at baseline (and for the whole run with `noSwitch`): index into the tab order.
  const home = order[scenario.holdTab ?? 0] ?? first.tabId;
  await run.select(home);
  await pause(5000);
  await run.sync("setup", { variant: kinds, cycles, dwellMs, order, leaves });
  await pause(2000);
  await run.sync("baseline", { cycle: 0, tab: home });
  for (let cycle = 1; cycle <= cycles; cycle++) {
    const target = order[((scenario.holdTab ?? 0) + cycle) % order.length];
    const switchedAt = Date.now();
    // Control run (`noSwitch`): identical timing, samples and workload but the tab never changes.
    const dwell = pause(dwellMs);
    if (!scenario.noSwitch) await run.select(target);
    await dwell;
    await run.sync(`switch-${cycle}`, {
      cycle,
      step: "visible",
      tab: target,
      switchedAt,
    });
  }
  await run.sync("cycles-complete");
  await run.settle();
}

/**
 * Records the smoothness of one gesture: starts the probe, runs it, lets the last frames land and
 * returns the summary.
 */
async function smoothly<T>(
  gesture: () => Promise<T>,
): Promise<{ result: T; smooth: SmoothSummary }> {
  const probe = installSmoothProbe();
  probe.start();
  const result = await gesture();
  // The final size lands when the gesture is over: wait for every grid to have it.
  const ended = performance.now();
  let settleMs = 0;
  while (probe.pending() > 0) {
    await pause(4);
    settleMs = performance.now() - ended;
    if (settleMs > 1500) {
      settleMs = -1;
      break;
    }
  }
  await pause(200);
  return { result, smooth: probe.stop(Math.round(settleMs)) };
}

type SplitLayout = {
  tabId: number;
  leaves: number[];
  dir: "row" | "col";
  /** Marker every prompt of the shell pane starts with (to count copies of it in scrollback). */
  promptMarker: string;
};

/**
 * Shell pane (10k lines of scrollback, then its prompt) next to an agent (`a`) or another shell
 * (`s`). Variants: `sa` zsh (the app's shell integration, OSC 133) + agent, `ba` bash without
 * any integration + agent, `ss` two zsh; `-col` stacks the panes instead of putting them side by
 * side. A shell at its prompt is what a resize erases and redraws.
 */
async function splitLayout(
  run: ScenarioRun,
  variant: string | undefined,
): Promise<SplitLayout> {
  const name = variant ?? "sa";
  const kinds = name.replace("-col", "");
  const dir = name.endsWith("-col") ? "col" : "row";
  const first = await run.booted();
  const promptMarker = kinds[0] === "b" ? "BPR> " : "ZPR> ";
  const fill = async (leafId: number, bash: boolean) => {
    // No shell integration for bash: it keeps its own prompt and Ghostty never erases it.
    if (bash) {
      run.write(leafId, "exec bash --noprofile --norc\r");
      await pause(1500);
    }
    run.write(leafId, "seq 1 10000\r");
    await run.waitFor(
      async () =>
        ((await run.app.readBuffer(leafId, 40)) ?? "").includes("10000"),
      `scrollback in terminal ${leafId}`,
    );
    await pause(500);
    // The marked prompt comes after the bulk output so none of its lines scroll away.
    run.write(leafId, bash ? "PS1='BPR> '\r" : "PROMPT='ZPR> '\r");
    await pause(500);
    run.write(leafId, "echo ready\r");
    await pause(500);
    run.write(leafId, "echo ready again\r");
    await pause(800);
  };
  await fill(first.leafId, kinds[0] === "b");
  const second = await run.app.splitActivePane(first.tabId, dir);
  if (second === null) throw new Error("split refused");
  await pause(800);
  await run.sessionReady(second);
  if (kinds[1] === "s") await fill(second, false);
  else await run.startAgent(second, "--history 3000");
  await pause(2000);
  return {
    tabId: first.tabId,
    leaves: [first.leafId, second],
    dir,
    promptMarker,
  };
}

/** Copies of the shell prompt and of the agent's live region in the scrollback of both panes. */
async function duplicates(run: ScenarioRun, layout: SplitLayout) {
  const count = (lines: string[], needle: string) =>
    lines.filter((line) => line.includes(needle)).length;
  const [shell, other] = await Promise.all(
    layout.leaves.map(async (leafId) =>
      ((await run.app.readBuffer(leafId, 100_000)) ?? "").split("\n"),
    ),
  );
  return {
    prompts: count(shell, layout.promptMarker),
    // The agent's region exists once; a second copy is left over from a repaint that missed.
    agentRegions: count(other, "esc to interrupt"),
    agentInputBoxes: count(other, 'Try "fix the failing test"'),
  };
}

export async function resizeScenario(run: ScenarioRun): Promise<void> {
  const { scenario } = run;
  const cycles = scenario.cycles ?? 3;
  const steps = scenario.steps ?? 120;
  const stepPoints = scenario.stepPoints ?? 4;
  const intervalMs = scenario.stepIntervalMs ?? 16;
  const live = scenario.live ?? true;
  let layout: SplitLayout | null = null;
  if (scenario.variant) {
    layout = await splitLayout(run, scenario.variant);
  } else {
    const first = await run.booted();
    await run.startAgent(first.leafId, "--history 3000");
  }
  await pause(3000);
  await run.sync("setup", {
    cycles,
    steps,
    stepPoints,
    intervalMs,
    live,
    leaves: layout?.leaves,
  });
  await pause(2000);
  await run.sync("baseline", {
    cycle: 0,
    dupes: layout ? await duplicates(run, layout) : undefined,
  });
  const drag = async (cycle: number, step: "shrink" | "grow") => {
    const sign = step === "shrink" ? -1 : 1;
    const { result, smooth } = await smoothly(() =>
      run.native({
        cmd: "resizeSteps",
        dw: sign * stepPoints,
        dh: (sign * stepPoints) / 2,
        count: steps,
        intervalMs,
        live,
        layersMid: cycle === 1 && step === "shrink",
      }),
    );
    await run.sync(`${step}-${cycle}`, { cycle, step, resize: result, smooth });
  };
  for (let cycle = 1; cycle <= cycles; cycle++) {
    // Growing first takes the window past the size the canvas was allocated for.
    const order = scenario.growFirst
      ? (["grow", "shrink"] as const)
      : (["shrink", "grow"] as const);
    for (const step of order) await drag(cycle, step);
  }
  await pause(1500);
  await run.sync("resize-settled", {
    dupes: layout ? await duplicates(run, layout) : undefined,
  });
  await run.settle();
}

/**
 * Drives a divider with DOM pointer events at `hz` samples a second along `position`. WebKit
 * reports `buttons` from the physical mouse, so a synthetic NSEvent drag looks released to the
 * divider library; pointer events dispatched here go through the library's own document
 * listeners and everything after them (layout, observers, the renderer) is the real path.
 * A late timer skips ahead to the sample for the time it woke at, like a mouse that coalesces.
 */
async function dragWithPointer(
  handle: HTMLElement,
  position: (index: number) => { x: number; y: number },
  events: number,
  hz: number,
): Promise<{ events: number; sent: number; lateMaxMs: number; ms: number }> {
  const capture = HTMLElement.prototype.setPointerCapture;
  // The synthetic pointer is not an active pointer to WebKit; capture would throw.
  HTMLElement.prototype.setPointerCapture = () => undefined;
  const fire = (
    type: string,
    target: EventTarget,
    point: { x: number; y: number },
    buttons: number,
  ) =>
    target.dispatchEvent(
      new PointerEvent(type, {
        bubbles: true,
        cancelable: true,
        composed: true,
        pointerId: 1,
        pointerType: "mouse",
        isPrimary: true,
        clientX: point.x,
        clientY: point.y,
        button: type === "pointermove" ? -1 : 0,
        buttons,
        view: window,
      }),
    );
  try {
    const start = position(0);
    fire("pointerdown", handle, start, 1);
    const began = performance.now();
    let sent = 0;
    let lateMax = 0;
    let index = 0;
    while (index < events) {
      const due = began + ((index + 1) * 1000) / hz;
      const wait = due - performance.now();
      if (wait > 0) await pause(wait);
      const now = performance.now();
      lateMax = Math.max(lateMax, now - due);
      index = Math.min(
        events,
        Math.max(index + 1, Math.floor(((now - began) * hz) / 1000)),
      );
      fire("pointermove", document, position(index), 1);
      sent += 1;
    }
    fire("pointerup", document, position(events), 0);
    return {
      events,
      sent,
      lateMaxMs: Math.round(lateMax * 10) / 10,
      ms: Math.round(performance.now() - began),
    };
  } finally {
    HTMLElement.prototype.setPointerCapture = capture;
  }
}

/** Divider drags with real mouse events: the divider sweeps back and forth like a hand would. */
export async function splitDragScenario(run: ScenarioRun): Promise<void> {
  const { scenario } = run;
  const cycles = scenario.cycles ?? 3;
  const seconds = scenario.dragS ?? 6;
  const amplitude = scenario.dragAmplitude ?? 0.2;
  const hz = scenario.mouseHz ?? 125;
  const layout = await splitLayout(run, scenario.variant ?? "sa");
  // The divider between the panes, not the sidebar's (the first handle in the document).
  const handle = () =>
    document
      .querySelector(`[data-pane-leaf="${layout.leaves[0]}"]`)
      ?.closest('[data-slot="resizable-panel-group"]')
      ?.querySelector<HTMLElement>(':scope > [data-slot="resizable-handle"]') ??
    null;
  await run.waitFor(() => handle() !== null, "pane divider");
  await pause(1000);
  await run.sync("setup", {
    cycles,
    seconds,
    amplitude,
    hz,
    leaves: layout.leaves,
    dir: layout.dir,
  });
  await pause(2000);
  await run.sync("baseline", {
    cycle: 0,
    dupes: await duplicates(run, layout),
  });
  for (let cycle = 1; cycle <= cycles; cycle++) {
    const el = handle();
    if (!el) throw new Error("pane divider disappeared");
    const rect = el.getBoundingClientRect();
    const vertical = layout.dir === "col";
    const x0 = rect.left + rect.width / 2;
    const y0 = rect.top + rect.height / 2;
    const room = vertical
      ? (el.parentElement?.clientHeight ?? 600)
      : (el.parentElement?.clientWidth ?? 1000);
    const swing = room * amplitude;
    const events = Math.round(seconds * hz);
    // Alternating drift: the divider never creeps toward its limit over the cycles.
    const drift = cycle % 2 === 1 ? 0.5 : -0.5;
    const position = (index: number) => {
      // Two full sweeps per drag, easing in and out at both ends, plus a drift that leaves the
      // divider away from where it started: the gesture has a final size to apply.
      const ease = Math.min(1, index / 10, (events - index) / 10);
      const offset =
        swing * Math.sin((2 * Math.PI * index) / (hz * (seconds / 2))) * ease +
        drift * swing * (index / events);
      return vertical ? { x: x0, y: y0 + offset } : { x: x0 + offset, y: y0 };
    };
    const { result: drag, smooth } = await smoothly(() =>
      dragWithPointer(el, position, events, hz),
    );
    await run.sync(`drag-${cycle}`, {
      cycle,
      step: "drag",
      drag,
      smooth,
    });
    await pause(1000);
  }
  await pause(1500);
  await run.sync("resize-settled", { dupes: await duplicates(run, layout) });
  await run.settle();
}

export async function occlusionScenario(run: ScenarioRun): Promise<void> {
  const { scenario } = run;
  const cycles = scenario.cycles ?? 20;
  const hiddenMs = scenario.hiddenMs ?? 3000;
  const visibleMs = scenario.visibleMs ?? 2000;
  const first = await run.booted();
  await run.startAgent(first.leafId);
  await pause(3000);
  await run.sync("setup", { cycles, hiddenMs, visibleMs });
  await pause(2000);
  await run.sync("baseline", { cycle: 0 });
  for (let cycle = 1; cycle <= cycles; cycle++) {
    const hide = await run.native({ cmd: "hide", mode: "orderout" });
    await run.native({ cmd: "sleep", ms: hiddenMs });
    await run.sync(`cycle-${cycle}-hidden`, { cycle, step: "hidden", hide });
    const show = await run.native({ cmd: "show", mode: "orderout" });
    await pause(visibleMs);
    await run.sync(`cycle-${cycle}-visible`, { cycle, step: "visible", show });
  }
  await run.sync("cycles-complete");
  await run.settle();
}

export async function agentsSteadyScenario(run: ScenarioRun): Promise<void> {
  const { scenario } = run;
  const durationS = scenario.durationS ?? 60;
  const warmupS = scenario.warmupS ?? 5;
  const hidden = scenario.hiddenAgents ?? 6;
  const first = await run.booted();
  await run.startAgent(first.leafId);
  for (let i = 0; i < hidden; i++)
    await run.newAgentTab(`agent ${i + 2}`, `--seed ${i + 2}`);
  await run.select(first.tabId);
  await pause(warmupS * 1000);
  await run.sync("setup-complete", { hiddenAgents: hidden });
  await run.sync("measure-start", { durationS });
  const start = performance.now();
  await pause(durationS * 1000);
  await run.sync("measure-end", { elapsedMs: performance.now() - start });
  await run.collectGarbage();
}
