import type { TerminalLinkHit } from "../core/terminalLinks";
import type { GhosttyTerminalModelApi } from "../GhosttyTerminalModel";
import type { TerminalFitQueueDiagnostics } from "../gpu/TerminalFitQueue";
import type {
  TerminalFontMetrics,
  TerminalGpuTheme,
} from "../gpu/terminalVisuals";
import type { WebGlCellRendererStats } from "./WebGlCellRenderer";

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

export function toError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}
