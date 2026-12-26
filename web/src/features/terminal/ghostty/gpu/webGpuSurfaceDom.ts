import type { TerminalLinkHit } from "../core/terminalLinks";
import type { GhosttyTerminalModelApi } from "../ghosttyTerminalModel";
import type { DeviceRect } from "./PaneRects";
import type { TerminalFitQueueDiagnostics } from "./TerminalFitQueue";
import type { TerminalFontMetrics, TerminalGpuTheme } from "./terminalVisuals";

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
