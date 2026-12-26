import type { Rgb } from "../core/packedCells";
import type { CssRect, DeviceRect } from "./paneRects";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";

/**
 * One WebGPU canvas for a whole window's terminal area, shared by every visible pane.
 *
 * WebKit (macOS 26) keeps the swapchain of a presented WebGPU canvas that was destroyed, and
 * the buffers of every swapchain a resizing canvas retires, until JavaScriptCore happens to
 * collect the wrappers (minutes). A canvas per pane therefore cost a swapchain on every tab
 * switch between different pane geometries (the panes' canvases were resized) and one per
 * step of a window drag. Here the canvas follows the terminal area only: a tab switch, a pane
 * split or a divider drag moves viewports inside it and never reallocates it, and a window
 * drag reallocates it at most twice (`CanvasBackingStore`, `GestureBacking`).
 *
 * Canvas textures are not preserved between frames, so a frame clears the canvas and draws
 * every visible pane into its device-pixel rectangle (`setViewport` plus `setScissorRect`, the
 * scissor stops glyph overhang from reaching a neighbour). Cell buffers stay resident on the
 * GPU and no per-cell work happens, so drawing panes that did not change costs encoding only.
 * A frame is still produced only when something changed (`windowFrameNeeded`).
 *
 * The canvas is never destroyed, unconfigured or shrunk while the runtime lives. It stays in
 * the document with its size when no pane is visible (an editor tab is active, the window is
 * occluded) and is only hidden.
 */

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
  return {
    r: color[0] / 255,
    g: color[1] / 255,
    b: color[2] / 255,
    a: 1,
  };
}

export function measureCssRect(element: HTMLElement): CssRect {
  const rect = element.getBoundingClientRect();
  return {
    left: rect.left,
    top: rect.top,
    width: rect.width,
    height: rect.height,
  };
}
