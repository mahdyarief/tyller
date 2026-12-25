import type { TerminalResizeSync } from "@/features/terminal/lib/terminalResizeSync";
import type { TerminalLinkHit } from "../core/terminalLinks";
import type { GhosttyTerminalModelApi } from "../GhosttyTerminalModel";
import type { GestureGrowth } from "../gpu/CanvasBackingStore";
import {
  type CssSize,
  gestureBackingBound,
  measureGestureBackingEnvironment,
} from "../gpu/GestureBacking";
import { fitTerminalViewport, TERMINAL_RIGHT_GUTTER_CSS_PX } from "../gpu/TerminalFit";
import type { TerminalFitQueueDiagnostics } from "../gpu/TerminalFitQueue";
import {
  type TerminalFontMetrics,
  type TerminalGpuTheme,
  rgbToCss,
} from "../gpu/terminalVisuals";
import type { TerminalSelectionController } from "../selection/TerminalSelectionController";
import type { WebGlCellRenderer, WebGlCellRendererStats } from "./WebGlCellRenderer";

export const CURSOR_BLINK_MS = 600;
export const TEXT_BLINK_MS = 600;
export const MAX_SURFACE_CELLS = 262_144;
/** Safe on every WebGL2 implementation Tyller runs on (MAX_TEXTURE_SIZE is at least 8192 there). */
export const WEBGL_MAX_BACKING_DIMENSION = 8192;

export type WebGlTerminalSurfaceOptions = {
  readonly model: GhosttyTerminalModelApi;
  readonly metrics: TerminalFontMetrics;
  readonly theme: TerminalGpuTheme;
  readonly cursorBlink: boolean;
  readonly cursorStyle: "block" | "underline" | "bar";
  readonly onResize: (cols: number, rows: number) => void;
  readonly onError: (error: Error) => void;
  readonly onFirstFrame?: () => void;
  readonly onFrame?: () => void;
  readonly onRequestFocus?: () => void;
  readonly onOpenLink?: (link: TerminalLinkHit) => void;
};

export type WebGlTerminalSurfaceStats = {
  readonly frames: number;
  readonly cols: number;
  readonly rows: number;
  readonly visible: boolean;
  readonly documentSuspended: boolean;
  readonly focused: boolean;
  readonly renderer: WebGlCellRendererStats | null;
  readonly rendererRecoveries: number;
  readonly fit: TerminalFitQueueDiagnostics;
};

export class WebGlTerminalSurface

export interface WebGlSurfaceElements {
  readonly input: HTMLTextAreaElement;
  readonly root: HTMLDivElement;
  readonly scrollbar: HTMLDivElement;
  readonly scrollbarContent: HTMLDivElement;
}

export function createWebGlSurfaceElements(theme: TerminalGpuTheme): WebGlSurfaceElements {
  const input = document.createElement("textarea");
  const root = document.createElement("div");
  const scrollbar = document.createElement("div");
  const scrollbarContent = document.createElement("div");
  root.className = "absolute inset-0 overflow-hidden";
  root.style.userSelect = "none";
  root.style.backgroundColor = rgbToCss(theme.background);
  root.setAttribute("data-tyller-ghostty-surface", "webgl");
  root.setAttribute("data-tyller-terminal-surface", "");
  input.setAttribute("aria-label", "Terminal input");
  input.setAttribute("autocapitalize", "off");
  input.setAttribute("autocomplete", "off");
  input.setAttribute("spellcheck", "false");
  input.style.cssText =
    "position:absolute;left:0;top:0;width:1px;height:1px;opacity:0;resize:none;pointer-events:none;";
  scrollbar.setAttribute("aria-label", "Terminal scrollback");
  scrollbar.setAttribute("role", "scrollbar");
  scrollbar.style.cssText =
    "position:absolute;inset:0 0 0 auto;z-index:10;width:11px;overflow-x:hidden;overflow-y:scroll;overscroll-behavior:contain;visibility:hidden;";
  scrollbarContent.style.cssText = "width:1px;height:1px;";
  scrollbar.append(scrollbarContent);
  root.append(input, scrollbar);
  return { input, root, scrollbar, scrollbarContent };
}

export function createWebGlGestureGrowth(
  host: HTMLElement | null,
  active: boolean,
  startInner: CssSize,
  scale: number,
): GestureGrowth | undefined {
  if (!active || !host) return undefined;
  return () =>
    gestureBackingBound(
      measureGestureBackingEnvironment(host, startInner, scale, WEBGL_MAX_BACKING_DIMENSION),
    );
}

export interface FitWebGlHostParams {
  readonly host: HTMLElement;
  readonly renderer: WebGlCellRenderer;
  readonly metrics: TerminalFontMetrics;
  readonly model: GhosttyTerminalModelApi;
  readonly resizeSync: TerminalResizeSync;
  readonly selection: TerminalSelectionController;
  readonly resizeInteractionActive: boolean;
  readonly gestureStartInner: CssSize;
  readonly scale: number;
  readonly observed: boolean;
  readonly measuredBounds?: Pick<DOMRectReadOnly, "width" | "height">;
  readonly onError: (error: Error) => void;
  readonly onViewportHeight: (height: number) => void;
  readonly updateScrollbar: () => void;
  readonly schedule: () => void;
  readonly scheduleRender: boolean;
}

export function fitWebGlHost(p: FitWebGlHostParams): void {
  const bounds = p.measuredBounds ?? p.host.getBoundingClientRect();
  p.onViewportHeight(Math.round(bounds.height));
  const fit = fitTerminalViewport(bounds.width, bounds.height, p.metrics, undefined, TERMINAL_RIGHT_GUTTER_CSS_PX);
  if (!fit) return;
  const { cols, rows, pixelWidth, pixelHeight } = fit;
  if (cols * rows > MAX_SURFACE_CELLS) {
    p.onError(new Error(`Terminal surface exceeds ${MAX_SURFACE_CELLS} visible cells`));
    return;
  }
  if (p.observed && p.resizeInteractionActive) return;
  const changed = p.resizeSync.request(cols, rows) === "applied";
  if (changed) p.selection.reconcile();
  const rendererChanged = p.renderer.resize(
    cols, rows, p.resizeInteractionActive,
    createWebGlGestureGrowth(p.host, p.resizeInteractionActive, p.gestureStartInner, p.scale),
  );
  if (changed || rendererChanged) p.model.setPixelSize(pixelWidth, pixelHeight);
  p.updateScrollbar();
  if (p.scheduleRender && (changed || rendererChanged)) p.schedule();
}

export function toError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}
