import { smoothHooks } from "@/core/smoothHooks";
import type { Rgb } from "../core/packedCells";
import { type CssRect, cssRectsEqual, type DeviceRect } from "./PaneRects";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";

export type WindowCanvasConfiguration = {
  readonly device: GPUDevice;
  readonly format: GPUTextureFormat;
  readonly generation: number;
};

/** What the window canvas needs from a pane to draw it. */
export interface WindowCanvasPane {
  /** Queue a missed fit before this frame. True if the pane must prepare. */
  recoverFit?(bounds: CssRect, scale: number, missedResize: boolean): boolean;
  /** The pane has uploaded a frame and its bind group is ready. */
  drawable(): boolean;
  /** Theme background; the first drawable pane's colour clears the canvas. */
  background(): Rgb;
  /** Encodes the pane's draw calls; viewport and scissor already cover its rectangle. */
  encode(pass: GPURenderPassEncoder, resources: WebGpuSharedResources): void;
  /** App lab: id in the smoothness probe. */
  readonly benchId?: number;
}

/** The pane's side of its membership in the window canvas. */
export type PaneBinding = {
  /** The pane host's rectangle changed (layout callback or explicit measurement). */
  setBounds(bounds: CssRect): void;
  /** The pane's rectangle in canvas device pixels; valid after `beginFrame`. */
  rect(): DeviceRect | null;
  /** The pane's pixels changed in a way only a window frame can show (resumed, restyled). */
  invalidate(): void;
};

export type PaneState = {
  readonly host: HTMLElement;
  css: CssRect | null;
  rect: DeviceRect | null;
  missedResize: boolean;
  /** Drawn at least once since it joined. */
  drawn: boolean;
};

export type WindowFrameStart = {
  /** The backing store was reallocated: the canvas is blank and everything must draw. */
  readonly reallocated: boolean;
  /** Panes whose rectangle or grid must be refreshed before drawing. */
  readonly moved: readonly WindowCanvasPane[];
};

export type WindowFrameResult = {
  readonly drawn: number;
  /** Panes drawn for the first time since they joined. */
  readonly revealed: readonly WindowCanvasPane[];
};

export type WindowCanvasStats = {
  readonly width: number;
  readonly height: number;
  readonly colorBytes: number;
  readonly panes: number;
  readonly drawable: number;
  /** Backing-store allocations since the canvas was created, including the first. */
  readonly reallocations: number;
  readonly frames: number;
  readonly geometryChecks: number;
  readonly geometryCorrections: number;
  readonly gestureActive: boolean;
  readonly reconfigured: number;
};

/**
 * The element a pane's canvas lives in: the terminal area marked `[data-terminal-area]` that
 * contains the host (a harness), else the area layer of the pane's `[data-terminal-stack]`
 * (`TerminalStack` keeps it beside the tab layers, not above them), else the host's parent.
 */
export function findTerminalArea(host: HTMLElement): HTMLElement {
  const ancestor = host.closest?.("[data-terminal-area]") as HTMLElement | null;
  if (ancestor) return ancestor;
  const layer = host
    .closest?.("[data-terminal-stack]")
    ?.querySelector(":scope > [data-terminal-area]") as HTMLElement | null;
  return layer ?? host.parentElement ?? host;
}

/** How long an empty canvas stays visible before it is hidden. */
export const HIDE_DELAY_MS = 250;

/** How often the layout is re-read while frames are produced, as a safety net (see below). */
export const GEOMETRY_CHECK_INTERVAL_MS = 1_000;

/**
 * A window frame is produced only when a pane's pixels changed, the canvas was reallocated or
 * a pane moved, appeared or disappeared, and only when something can be drawn. An unchanged
 * frame acquires no texture.
 */
export function windowFrameNeeded(state: {
  readonly paneChanged: boolean;
  readonly dirty: boolean;
  readonly reallocated: boolean;
  readonly moved: number;
  readonly drawable: number;
}): boolean {
  if (state.drawable === 0) return false;
  return (
    state.paneChanged || state.dirty || state.reallocated || state.moved > 0
  );
}

export type WindowCanvasHooks = { readonly requestFrame: () => void };

export function textureLimit(device: GPUDevice): number {
  return device.limits?.maxTextureDimension2D ?? 8192;
}

export function rgbClear(color: Rgb): GPUColor {
  return { r: color[0] / 255, g: color[1] / 255, b: color[2] / 255, a: 1 };
}

export function encodeWindowPass(
  panes: Map<WindowCanvasPane, PaneState>,
  context: GPUCanvasContext,
  encoder: GPUCommandEncoder,
  resources: WebGpuSharedResources,
): WindowFrameResult {
  let clear: GPUColor | null = null;
  const drawable: Array<[WindowCanvasPane, PaneState]> = [];
  for (const entry of panes) {
    if (!entry[1].rect || !entry[0].drawable()) continue;
    drawable.push(entry);
    clear ??= rgbClear(entry[0].background());
  }
  if (!clear) return { drawn: 0, revealed: [] };
  const pass = encoder.beginRenderPass({
    label: "Tyller terminal window pass",
    colorAttachments: [{
      view: context.getCurrentTexture().createView(),
      clearValue: clear, loadOp: "clear", storeOp: "store",
    }],
  });
  const revealed: WindowCanvasPane[] = [];
  for (const [pane, state] of drawable) {
    const rect = state.rect as DeviceRect;
    pass.setViewport(rect.x, rect.y, rect.width, rect.height, 0, 1);
    pass.setScissorRect(rect.x, rect.y, rect.width, rect.height);
    pane.encode(pass, resources);
    if (!state.drawn) { state.drawn = true; revealed.push(pane); }
  }
  pass.end();
  if (__TYLLER_BENCH__) {
    const now = performance.now();
    for (const [pane] of drawable) if (pane.benchId !== undefined) smoothHooks()?.drawn(pane.benchId, now);
  }
  return { drawn: drawable.length, revealed };
}

export function reconcilePaneRects(panes: Map<WindowCanvasPane, PaneState>): { corrections: number; stale: boolean } {
  let corrections = 0;
  let stale = false;
  for (const state of panes.values()) {
    const rect = state.host.getBoundingClientRect();
    const next: CssRect = { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
    if (cssRectsEqual(state.css, next)) continue;
    if (state.css) {
      corrections += 1;
      if (state.css.width !== next.width || state.css.height !== next.height) state.missedResize = true;
    }
    state.css = next;
    stale = true;
  }
  return { corrections, stale };
}
