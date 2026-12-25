import type { TerminalLinkHit } from "../core/terminalLinks";
import type { GhosttyTerminalModelApi } from "../GhosttyTerminalModel";
import type { DeviceRect } from "./PaneRects";
import type { ScreenUniformState } from "./ScreenUniform";
import type { TerminalFitQueueDiagnostics } from "./TerminalFitQueue";
import {
  type TerminalFontMetrics,
  type TerminalGpuTheme,
  rgbToCss,
} from "./terminalVisuals";

export const GLYPH_HOLD_MS = 50;
export const CURSOR_BLINK_MS = 600;
export const TEXT_BLINK_MS = 600;

export type WebGpuTerminalSurfaceOptions = {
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

export type WebGpuTerminalSurfaceStats = {
  readonly frames: number;
  /** The pane's rectangle in the shared window canvas, device pixels; null before layout. */
  readonly viewport: DeviceRect | null;
  /** Grid changes applied (model and PTY resized together) and held back while a resize gesture was live. */
  readonly gridResizes: number;
  readonly deferredGridResizes: number;
  readonly cellCompactions: number;
  readonly cellCapacity: number;
  readonly bufferBytes: number;
  readonly cpuBufferBytes: number;
  readonly gpuBufferBytes: number;
  readonly canvasColorBytes: number;
  readonly estimatedSwapchainBytes: number;
  readonly cols: number;
  readonly rows: number;
  readonly scale: number;
  readonly deviceCellWidth: number;
  readonly deviceCellHeight: number;
  readonly visible: boolean;
  readonly documentSuspended: boolean;
  readonly focused: boolean;
  readonly uploads: number;
  readonly uploadedBytes: number;
  readonly pendingGlyphs: number;
  readonly fit: TerminalFitQueueDiagnostics;
};


export interface WebGpuSurfaceElements {
  readonly input: HTMLTextAreaElement;
  readonly root: HTMLDivElement;
  readonly scrollbar: HTMLDivElement;
  readonly scrollbarContent: HTMLDivElement;
}

export function createWebGpuSurfaceElements(theme: TerminalGpuTheme): WebGpuSurfaceElements {
  const input = document.createElement("textarea");
  const root = document.createElement("div");
  const scrollbar = document.createElement("div");
  const scrollbarContent = document.createElement("div");
  root.className = "absolute inset-0 overflow-hidden";
  root.style.userSelect = "none";
  root.style.backgroundColor = rgbToCss(theme.background);
  root.setAttribute("data-tyller-ghostty-surface", "webgpu");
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

/**
 * While the grid is waiting for a resize gesture to end, a pane that became shorter than its
 * grid shows the grid moved up, just enough to keep the cursor row on screen (a prompt at the
 * bottom stays visible, as in a native terminal) and never past the grid's own height.
 * Narrower panes clip on the right, taller or wider ones are padded with the background.
 */
export function computeGridShift(
  state: ScreenUniformState,
  cursor: ReturnType<GhosttyTerminalModelApi["cursor"]>,
  waitingForGesture: boolean,
): number {
  if (!waitingForGesture) return 0;
  const cell = state.cellHeight;
  const deficit = state.rows * cell - state.viewport.height;
  if (deficit <= 0) return 0;
  const row = Math.min(state.rows - 1, Math.max(0, cursor.y));
  return Math.min(deficit, Math.max(0, (row + 1) * cell - state.viewport.height));
}

/** Asks for the exact device-pixel box where the engine supports it. */
export function observeHost(observer: ResizeObserver, host: HTMLElement): void {
  try {
    observer.observe(host, { box: "device-pixel-content-box" });
  } catch {
    observer.observe(host);
  }
}

export function toError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}
