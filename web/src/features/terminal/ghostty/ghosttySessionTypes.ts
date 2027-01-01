import type { TerminalBackendKind } from "@/features/terminal/backend/contracts";
import { BoundedPtyWriter } from "@/features/terminal/lib/BoundedPtyWriter";
import type { DevServerUrlScanner } from "@/features/terminal/lib/devServers";
import { PtyResizeDelivery } from "@/features/terminal/lib/ptyResizeDelivery";
import type { TerminalSearchController } from "@/features/terminal/search/TerminalSearchController";
import type { createPtyBridge, PtySession } from "../lib/ptyBridge";
import type { TerminalLinkHit } from "./core/terminalLinks";
import type { GhosttyTerminalModelApi } from "./ghosttyTerminalModel";
import type { TerminalFontSpec } from "./gpu/terminalVisuals";
import type { WebGpuTerminalSurface } from "./gpu/WebGpuTerminalSurface";
import type { GhosttyInputController } from "./input/GhosttyInputController";
import type { MacOptionAsAlt } from "./input/macOptionAsAlt";
import type { TextTerminalSurface } from "./TextTerminalSurface";
import type { TerminalCoreSession } from "./terminalCoreSession";
import type {
  WebGlTerminalSurface,
  WebGlTerminalSurfaceOptions,
} from "./webgl/WebGlTerminalSurface";

export type GhosttyBackend = Extract<TerminalBackendKind, `ghostty-${string}`>;
export type GhosttySurface =
  | WebGpuTerminalSurface
  | WebGlTerminalSurface
  | TextTerminalSurface;
export type GhosttySurfaceBaseOptions = Omit<
  WebGlTerminalSurfaceOptions,
  "onError"
>;
export type GhosttySessionFailure = {
  kind: "startup" | "renderer";
  message: string;
};

export const DEFAULT_COLS = 80;
export const DEFAULT_ROWS = 24;

export type Callbacks = {
  onModel?: (model: GhosttyTerminalModelApi | null) => void;
  onError?: (error: GhosttySessionFailure | null) => void;
  onPty?: (id: number | undefined) => void;
  onSearchReady?: (search: TerminalSearchController) => void;
  onExit?: (code: number) => void;
  onTitle?: (title: string) => void;
  onCwd?: (cwd: string) => void;
  /**
   * A dev server address printed by this terminal's output (row 188).
   * Integration enriches it with the space and feeds the status bar.
   */
  onDevServer?: (event: {
    leafId: number;
    ptyInstance: number | null;
    url: string;
    port: number;
  }) => void;
};

export type GhosttySession = {
  readonly leafId: number;
  readonly backend: GhosttyBackend;
  services: GhosttySessionServices;
  tabId: number | undefined;
  nativeInitFailed: boolean;
  readonly blocksEnabled: boolean;
  initialCwd: string | undefined;
  /** Explicit shell for this leaf, or undefined for the setting's shell. */
  shell: string | undefined;
  /** Dev-server address scan of this terminal's output (row 188). */
  devScanner: DevServerUrlScanner | null;
  devUrls: Set<string>;
  lastCwd: string | null;
  model: GhosttyTerminalModelApi | null;
  setPaneVisible?: TerminalCoreSession["setPaneVisible"];
  surface: GhosttySurface | null;
  surfaceOptions: GhosttySurfaceBaseOptions | null;
  input: GhosttyInputController | null;
  cancelFocusRetry: (() => void) | null;
  pty: PtySession | null;
  ptyResize: PtyResizeDelivery;
  writer: BoundedPtyWriter;
  container: HTMLDivElement | null;
  callbacks: Callbacks;
  visible: boolean;
  focused: boolean;
  startupError: string | null;
  rendererError: string | null;
  shellExited: boolean;
  /** OSC 133 has been seen, so `commandRunning` can be trusted. */
  promptIntegrated: boolean;
  commandRunning: boolean;
  /** The shell's prompts say whether a command started. */
  commandTracked: boolean;
  disposed: boolean;
  generation: number;
  initializing: Promise<void> | null;
  startup: GhosttyStartupTimings;
  font: TerminalFontSpec;
};

export type GhosttyStartupTimings = {
  startedAt: number;
  fontsReadyMs: number | null;
  coreReadyMs: number | null;
  gpuReadyMs: number | null;
  modelReadyMs: number | null;
  surfaceReadyMs: number | null;
  ptyReadyMs: number | null;
  firstOutputMs: number | null;
  firstFrameMs: number | null;
  firstPromptMs: number | null;
};

export type GhosttySessionPreferences = {
  terminalCursorBlink: GhosttySurfaceBaseOptions["cursorBlink"];
  terminalCursorStyle: GhosttySurfaceBaseOptions["cursorStyle"];
  terminalScrollback: number;
  terminalShell: string;
  terminalScrollSpeed: number;
  terminalMacOptionAsAlt: MacOptionAsAlt;
  smartCopyPaste: boolean;
  terminalPasteWithoutPrompt: boolean;
};

export type GhosttySessionServices = {
  getPreferences(): GhosttySessionPreferences;
  showCopyFailure(): void;
  openPty: ReturnType<typeof createPtyBridge>;
  isAgentActive(ptyId: number): boolean;
  localClipboard?: boolean;
  /** Confirmed by the PTY adapter, never inferred from activity. */
  acceptsClipboardImage?(ptyId: number): boolean;
  pasteImage(id: number, file?: Blob): Promise<string | null>;
  activateLink(
    link: TerminalLinkHit,
    context: {
      leafId: number;
      cwd: string | null;
      isCurrent: () => boolean;
      focus: () => void;
    },
  ): void;
};

export type Attachment = {
  leafId: number;
  tabId?: number;
  backend: GhosttyBackend;
  container: HTMLDivElement | null;
  initialCwd?: string;
  /** Explicit shell for this leaf; absent means the setting's shell. */
  shell?: string | null;
  blocks: boolean;
  callbacks: Callbacks;
  font: TerminalFontSpec;
  services: GhosttySessionServices;
};

export function sessionFailure(
  session: GhosttySession,
): GhosttySessionFailure | null {
  if (session.startupError)
    return { kind: "startup", message: session.startupError };
  if (session.rendererError)
    return { kind: "renderer", message: session.rendererError };
  return null;
}

export function logSurfaceError(backend: GhosttyBackend, error: Error): void {
  console.error(`[tyller] ${backend} surface failed:`, error);
}

export function isWebGlUnavailable(error: Error): boolean {
  return /webgl2 is unavailable in this webview/i.test(error.message);
}

export function toError(e: unknown): Error {
  if (e instanceof Error) return e;
  const m = (e as { message?: unknown })?.message;
  return new Error(
    typeof m === "string"
      ? m
      : typeof e === "string"
        ? e
        : (JSON.stringify(m ?? e) ?? String(m ?? e)),
  );
}

export function createStartupTimings(): GhosttyStartupTimings {
  return {
    startedAt: performance.now(),
    fontsReadyMs: null,
    coreReadyMs: null,
    gpuReadyMs: null,
    modelReadyMs: null,
    surfaceReadyMs: null,
    ptyReadyMs: null,
    firstOutputMs: null,
    firstFrameMs: null,
    firstPromptMs: null,
  };
}

export function createGhosttySession(
  leafId: number,
  backend: GhosttyBackend,
  services: GhosttySessionServices,
  initialCwd: string | undefined,
  font: TerminalFontSpec,
  blocksEnabled: boolean,
  getPty: () => PtySession | null | undefined,
): GhosttySession {
  const ptyResize = new PtyResizeDelivery((cols, rows) => {
    const pty = getPty();
    if (!pty) return false;
    void pty.resize(cols, rows);
    return true;
  });
  return {
    leafId,
    backend,
    services,
    tabId: undefined,
    nativeInitFailed: false,
    blocksEnabled,
    initialCwd,
    shell: undefined,
    devScanner: null,
    devUrls: new Set(),
    lastCwd: null,
    model: null,
    surface: null,
    surfaceOptions: null,
    input: null,
    cancelFocusRetry: null,
    pty: null,
    ptyResize,
    writer: new BoundedPtyWriter((error) => {
      console.error("[tyller] Ghostty PTY write failed:", error);
    }),
    container: null,
    callbacks: {},
    visible: false,
    focused: false,
    startupError: null,
    rendererError: null,
    shellExited: false,
    promptIntegrated: false,
    commandRunning: false,
    commandTracked: false,
    disposed: false,
    generation: 0,
    initializing: null,
    startup: createStartupTimings(),
    font,
  };
}
