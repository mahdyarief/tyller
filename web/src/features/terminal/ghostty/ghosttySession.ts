import type { TerminalCoreSession } from "./terminalCoreSession";
import { ensureMonoFontsLoaded } from "@/core/fonts";
import type { TerminalBackendKind } from "@/features/terminal/backend/contracts";
import {
  selectedTerminalCore,
  type TerminalCoreKind,
} from "@/features/terminal/backend/selection";
import {
  disposeGhosttyBlocks,
  ghosttyBlocks,
} from "@/features/terminal/ghostty/blockSessionRegistry";
import { loadSessionRenderer } from "@/features/terminal/ghostty/loadSessionRenderer";
import { initializeSessionGeneration as startSessionInitialization } from "@/features/terminal/ghostty/sessionInitialization";
import { BoundedPtyWriter } from "@/features/terminal/lib/BoundedPtyWriter";
import {
  DevServerUrlScanner,
  MAX_DEV_SERVERS_PER_TERMINAL,
} from "@/features/terminal/lib/devServers";
import { LatestClipboardWrite } from "@/features/terminal/lib/LatestClipboardWrite";
import {
  forgetLeafPresentation,
  setLeafPresentation,
} from "@/features/terminal/lib/ptyPresentation";
import { PtyResizeDelivery } from "@/features/terminal/lib/ptyResizeDelivery";
import type { TerminalSearchController } from "@/features/terminal/search/TerminalSearchController";
import type { createPtyBridge, PtySession } from "../lib/ptyBridge";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import {
  type PasteSnapshot,
  writeTerminalClipboard,
} from "../lib/terminalClipboard";
import { loadAdaptedCore } from "./adaptedCore";
import { GhosttySemanticEventRouter } from "./core/GhosttySemanticEventRouter";
import type { TerminalLinkHit } from "./core/terminalLinks";
import type {
  GhosttyTerminalModelApi,
  GhosttyTerminalModelOptions,
} from "./GhosttyTerminalModel";
import {
  fontSpecKey,
  measureTerminalFont,
  readTerminalGpuTheme,
  rgbToInt,
  type TerminalFontSpec,
} from "./gpu/terminalVisuals";
import { getWebGpuTerminalRuntime } from "./gpu/WebGpuTerminalRuntime";
import { WebGpuTerminalSurface } from "./gpu/WebGpuTerminalSurface";
import {
  initializeTerminalCore,
  NativeTerminalInitializationError,
} from "./initializeTerminalCore";
import { GhosttyInputController } from "./input/GhosttyInputController";
import { TextTerminalSurface } from "./TextTerminalSurface";
import type { MacOptionAsAlt } from "./input/macOptionAsAlt";
import {
  encodeTerminalSubmission,
  enqueueTerminalInput,
} from "./input/terminalInputEncoding";
import type {
  WebGlTerminalSurface,
  WebGlTerminalSurfaceOptions,
} from "./webgl/WebGlTerminalSurface";

export type GhosttyBackend = Extract<TerminalBackendKind, `ghostty-${string}`>;
type GhosttySurface =
  | WebGpuTerminalSurface
  | WebGlTerminalSurface
  | TextTerminalSurface;
type GhosttySurfaceBaseOptions = Omit<WebGlTerminalSurfaceOptions, "onError">;
export type GhosttySessionFailure = {
  kind: "startup" | "renderer";
  message: string;
};

const DEFAULT_COLS = 80;
const DEFAULT_ROWS = 24;

type Callbacks = {
  onModel?: (model: GhosttyTerminalModelApi | null) => void;
  onError?: (error: GhosttySessionFailure | null) => void;
  onPty?: (id: number | undefined) => void;
  onSearchReady?: (search: TerminalSearchController) => void;
  onExit?: (code: number) => void;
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

type GhosttyStartupTimings = {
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

const sessions = new Map<number, GhosttySession>();
const textEncoder = new TextEncoder();
const oscClipboard = new LatestClipboardWrite(writeTerminalClipboard);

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

type GhosttySessionServices = {
  getPreferences(): GhosttySessionPreferences;
  showCopyFailure(): void;
  openPty: ReturnType<typeof createPtyBridge>;
  isAgentActive(ptyId: number): boolean;
  pasteImage(): Promise<string | null>;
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

type Attachment = {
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

export function mountGhosttySession(options: Attachment) {
  const {
    leafId,
    backend,
    initialCwd,
    font,
    services,
    blocks,
    container,
    callbacks,
  } = options;
  const session = ensureSession(
    leafId,
    backend,
    services,
    initialCwd,
    font,
    blocks,
  );
  session.services = services;
  session.tabId = options.tabId;
  // An explicit shell from a later mount (the tab's shell menu) applies to
  // the next PTY open of a fresh session; a live PTY keeps its shell.
  if (options.shell) session.shell = options.shell;
  session.container = container;
  session.callbacks = callbacks;
  callbacks.onPty?.(session.pty?.id);
  callbacks.onModel?.(session.model);
  callbacks.onError?.(sessionFailure(session));
  if (session.surface) {
    callbacks.onSearchReady?.(session.surface.searchController());
  }
  if (session.lastCwd !== null) callbacks.onCwd?.(session.lastCwd);
  void initializeSession(session);
  void updateSessionFont(session, font);

  const isAttached = () => !session.disposed && session.callbacks === callbacks;
  let presented = false;
  return {
    setFont(next: TerminalFontSpec) {
      if (isAttached()) void updateSessionFont(session, next);
    },
    setPresentation(visible: boolean, focused: boolean) {
      if (!isAttached()) return;
      if (
        presented &&
        visible === session.visible &&
        focused === session.focused
      )
        return;
      presented = true;
      updatePresentation(session, visible, focused);
    },
    setCursorOptions(
      cursorBlink: GhosttySessionPreferences["terminalCursorBlink"],
      cursorStyle: GhosttySessionPreferences["terminalCursorStyle"],
    ) {
      if (isAttached()) updateCursorOptions(session, cursorBlink, cursorStyle);
    },
    dispose() {
      if (!isAttached()) return;
      updatePresentation(session, false, false);
      session.container = null;
      session.callbacks =
        options.tabId === undefined
          ? {}
          : { onCwd: callbacks.onCwd, onExit: callbacks.onExit };
    },
  };
}

export function ghosttyBackendForLeaf(
  leafId: number,
): GhosttyBackend | undefined {
  return sessions.get(leafId)?.backend;
}

function updateCursorOptions(
  session: GhosttySession,
  cursorBlink: GhosttySessionPreferences["terminalCursorBlink"],
  cursorStyle: GhosttySessionPreferences["terminalCursorStyle"],
): void {
  const options = session.surfaceOptions;
  if (
    !options ||
    (options.cursorBlink === cursorBlink && options.cursorStyle === cursorStyle)
  )
    return;
  session.surface?.setCursorOptions(cursorBlink, cursorStyle);
  session.surfaceOptions = { ...options, cursorBlink, cursorStyle };
}

function updatePresentation(
  session: GhosttySession,
  visible: boolean,
  focused: boolean,
) {
  const { leafId } = session;
  session.visible = visible;
  session.focused = focused;
  if (!visible || !focused) session.cancelFocusRetry?.();
  setLeafPresentation(leafId, visible, focused);
  if (!session.shellExited && session.setPaneVisible?.(visible) && visible)
    session.pty?.requestNativeRefresh?.();
  ghosttyBlocks(leafId)?.setVisible(visible);
  const surface = session.surface;
  if (
    !surface ||
    (session.rendererError && !(surface instanceof TextTerminalSurface))
  )
    return;
  if (visible && session.container) {
    try {
      attachGhosttySurface(session, surface);
    } catch (error) {
      reportRendererFailure(session, toError(error));
    }
  } else {
    surface.setVisible(false);
    surface.detach();
  }
}

export function ghosttySessionActions(leafId: number) {
  async function writeAtPrompt(
    data: string,
    stillFocused?: () => boolean,
  ) {
    const session = sessions.get(leafId);
    const pty = session?.pty;
    if (!session || !pty) return false;

    const { writeAtShellPrompt } = await import(
      "../lib/promptInjection"
    );
    if (
      sessions.get(leafId) !== session ||
      session.pty !== pty ||
      stillFocused?.() === false
    )
      return false;

    const agentActive = () => session.services.isAgentActive(pty.id);
    return writeAtShellPrompt(session, data, agentActive);
  }

  return {
    writeAtPrompt,
    focus: () => focusGhosttySession(leafId),
    getSelection: () => ghosttySelectionForLeaf(leafId),
    applyTheme() {
      const session = sessions.get(leafId);
      if (session) applyThemeToSession(session);
    },
    retry() {
      const session = sessions.get(leafId);
      if (!session) return;
      if (session.rendererError) {
        void recoverGhosttyRenderer(session, session.generation);
        return;
      }
      void respawnGhosttySession(leafId).catch((error: unknown) => {
        if (sessions.get(leafId) !== session) return;
        session.callbacks.onError?.({
          kind: "startup",
          message: toError(error).message,
        });
      });
    },
  };
}

function applyThemeToSession(session: GhosttySession): void {
  if (!session.model || !session.surface) return;
  const theme = readTerminalGpuTheme();
  session.model.setColors(
    rgbToInt(theme.foreground),
    rgbToInt(theme.background),
    rgbToInt(theme.cursor),
    theme.palette.map(rgbToInt),
  );
  session.surface.setTheme(theme);
  void session.pty?.setColors(theme).catch(() => {});
  if (session.surfaceOptions)
    session.surfaceOptions = { ...session.surfaceOptions, theme };
}

export function hasGhosttySession(leafId: number): boolean {
  return sessions.has(leafId);
}

export function writeToGhosttySession(leafId: number, data: string): boolean {
  const session = sessions.get(leafId);
  if (!session || session.shellExited || session.disposed) return false;
  return enqueueTerminalInput(session, textEncoder.encode(data));
}

export function submitToGhosttySession(leafId: number, text: string): boolean {
  const session = sessions.get(leafId);
  if (!session || session.shellExited || session.disposed) return false;
  const accepted = session.model?.nativeInput
    ? session.model.nativeInput({ kind: "submit", text })
    : enqueueTerminalInput(
        session,
        textEncoder.encode(
          encodeTerminalSubmission(
            text,
            session.model?.modes().bracketedPaste ?? false,
          ),
        ),
      );
  if (accepted) {
    // The next command must not receive text requested by the old prompt.
    session.input?.cancelPendingPastes();
    session.commandTracked = false;
    const blocks = ghosttyBlocks(leafId);
    if (blocks) {
      blocks.everSubmitted = true;
      blocks.controller?.submitted(text);
      blocks.changed();
    }
  }
  return accepted;
}

export function interruptGhosttySession(leafId: number): boolean {
  const session = sessions.get(leafId);
  if (!session?.writer.enqueue(Uint8Array.of(3), true)) return false;
  session.input?.cancelPendingPastes();
  return true;
}

export function clearGhosttySession(leafId: number): boolean {
  const session = sessions.get(leafId);
  if (!session?.model || session.disposed) return false;
  ghosttyBlocks(leafId)?.controller?.clear();
  session.model.clear();
  focusGhosttySession(leafId);
  return true;
}

export function queuePromptPaste(
  leafId: number,
  text: PasteSnapshot,
  insert: (text: string) => void,
): boolean {
  return sessions.get(leafId)?.input?.deferPaste(text, insert) ?? false;
}

export function ghosttyReadyForText(leafId: number): boolean {
  const session = sessions.get(leafId);
  if (!session || session.shellExited || session.disposed) return false;
  if (ghosttyBlocks(leafId)?.getMode() === "prompt") return false;
  return session.model?.modes().bracketedPaste === true;
}

export function pasteIntoGhosttySession(leafId: number, text: string): boolean {
  const blocks = ghosttyBlocks(leafId);
  if (blocks?.getMode() === "prompt" && blocks.paste) {
    blocks.paste(text);
    return true;
  }
  const session = sessions.get(leafId);
  if (!session?.input) return false;
  session.input.paste(text);
  session.surface?.focus();
  return true;
}

export function ghosttySelectionForLeaf(leafId: number): string | null {
  return sessions.get(leafId)?.surface?.getSelection() ?? null;
}

export function copyNativeSelectionForLeaf(
  leafId: number,
  clear = false,
): boolean {
  return sessions.get(leafId)?.input?.copyNativeSelection?.(clear) ?? false;
}

export function ghosttyCwdForLeaf(leafId: number): string | null {
  return sessions.get(leafId)?.lastCwd ?? null;
}

export async function whenGhosttySessionReady(
  leafId: number,
): Promise<boolean> {
  const session = sessions.get(leafId);
  if (!session) return false;
  await session.initializing;
  return (
    !!session.pty &&
    !!session.model &&
    !session.startupError &&
    !session.disposed
  );
}

export function ghosttyPtyIdForLeaf(leafId: number): number | null {
  return sessions.get(leafId)?.pty?.id ?? null;
}

export function disposeGhosttySession(leafId: number): boolean {
  const session = sessions.get(leafId);
  if (!session) return false;
  session.disposed = true;
  session.generation += 1;
  session.cancelFocusRetry?.();
  session.input?.dispose();
  session.surface?.dispose();
  disposeGhosttyBlocks(leafId);
  session.model?.dispose();
  session.ptyResize.reset();
  session.writer.dispose();
  void session.pty?.detach();
  session.pty = null;
  sessions.delete(leafId);
  forgetLeafPresentation(leafId);
  return true;
}

async function respawnGhosttySession(
  leafId: number,
  cwd?: string,
): Promise<boolean> {
  const session = sessions.get(leafId);
  if (!session || session.disposed) return false;
  session.generation += 1;
  session.callbacks.onPty?.(undefined);
  session.writer.detach();
  disposeSessionPresentation(session);
  await session.pty?.detach();
  session.pty = null;
  session.shellExited = false;
  session.promptIntegrated = false;
  session.commandRunning = false;
  session.commandTracked = false;
  session.lastCwd = null;
  session.initialCwd = cwd ?? session.initialCwd;
  session.startupError = null;
  session.rendererError = null;
  session.callbacks.onError?.(null);
  session.initializing = null;
  await initializeSession(session);
  return true;
}

function disposeSessionPresentation(session: GhosttySession): void {
  session.cancelFocusRetry?.();
  session.input?.dispose();
  session.input = null;
  session.surface?.dispose();
  session.surface = null;
  session.surfaceOptions = null;
  ghosttyBlocks(session.leafId)?.detach();
  session.model?.dispose();
  session.model = null;
  session.setPaneVisible = undefined;
  session.callbacks.onModel?.(null);
  session.ptyResize.reset();
  session.writer.clear();
}

/** Live sessions, for the lazily loaded diagnostics (`sessionDiagnostics.ts`). */
export function ghosttySessionsForDiagnostics() {
  return sessions.values();
}

function ensureSession(
  leafId: number,
  backend: GhosttyBackend,
  services: GhosttySessionServices,
  initialCwd: string | undefined,
  font: TerminalFontSpec,
  blocksEnabled: boolean,
): GhosttySession {
  const existing = sessions.get(leafId);
  if (existing) {
    if (existing.backend !== backend) {
      throw new Error(
        `Ghostty backend changed for live leaf ${leafId}; reload is required`,
      );
    }
    return existing;
  }
  const ptyResize = new PtyResizeDelivery((cols, rows) => {
    const pty = sessions.get(leafId)?.pty;
    if (!pty) return false;
    void pty.resize(cols, rows);
    return true;
  });
  const session: GhosttySession = {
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
  sessions.set(leafId, session);
  return session;
}

function initializeSession(session: GhosttySession): Promise<void> {
  return startSessionInitialization(
    session,
    (generation) =>
      initializeTerminalCore(
        session.nativeInitFailed ? "adapted" : selectedTerminalCore(),
        (kind) => initializeSessionGeneration(session, generation, kind),
        () => !session.disposed && generation === session.generation,
        (error) => {
          session.nativeInitFailed = true;
          disposeSessionPresentation(session);
          session.rendererError = null;
          session.callbacks.onError?.(null);
          console.warn(
            `[tyller] Native terminal initialization failed for pane ${session.leafId}; using adapted WASM:`,
            error.message,
          );
        },
      ),
    (error) => {
      session.cancelFocusRetry?.();
      session.shellExited = session.pty === null;
      if (!session.pty) disposeSessionPresentation(session);
      session.startupError = toError(error).message;
      console.error("[tyller] Ghostty session initialization failed:", error);
      session.callbacks.onError?.(sessionFailure(session));
    },
  );
}

async function initializeSessionGeneration(
  session: GhosttySession,
  generation: number,
  core: TerminalCoreKind,
): Promise<void> {
  const preferences = session.services.getPreferences();
  const startup = createStartupTimings();
  session.startup = startup;
  const alive = () => !session.disposed && generation === session.generation;
  const mark = (key: keyof Omit<GhosttyStartupTimings, "startedAt">) => {
    if (alive() && startup[key] === null) {
      startup[key] = performance.now() - startup.startedAt;
    }
  };
  const theme = readTerminalGpuTheme();
  const coreReady = (
    core === "native"
      ? import("./core/nativeSession")
          .then(({ createNativeSession }) => createNativeSession)
          .catch((error: unknown) => {
            throw new NativeTerminalInitializationError(error);
          })
      : loadAdaptedCore()
  ).then((createCore) => {
    mark("coreReadyMs");
    return createCore;
  });
  const metricsPromise = (async () => {
    await ensureMonoFontsLoaded();
    await document.fonts.ready;
    const initialFont = session.font;
    let metrics = await measureTerminalFont(initialFont);
    if (fontSpecKey(initialFont) !== fontSpecKey(session.font)) {
      metrics = await measureTerminalFont(session.font);
    }
    mark("fontsReadyMs");
    return metrics;
  })();
  let webGpuError: Error | null = null;
  const rendererPromise = (async () => {
    if (session.backend === "ghostty-webgpu") {
      try {
        await getWebGpuTerminalRuntime();
      } catch (error) {
        webGpuError = toError(error);
      }
    }
    mark("gpuReadyMs");
  })();
  const [metrics, createCore, blockModule] = await Promise.all([
    metricsPromise,
    coreReady,
    session.blocksEnabled ? import("./ghosttyBlockSessions") : undefined,
    rendererPromise,
  ]);
  if (!alive()) return;
  blockModule?.ensureGhosttyBlocks(session.leafId).setVisible(session.visible);

  const semanticEvents = new GhosttySemanticEventRouter({
    onCwd: (cwd) => {
      if (session.lastCwd === cwd) return;
      session.lastCwd = cwd;
      session.callbacks.onCwd?.(cwd);
    },
    onClipboard: (text) => {
      oscClipboard.enqueue(text);
    },
    onPromptEnd: (reportsCommandStart) => {
      session.commandTracked = reportsCommandStart;
    },
    onCommandState: (running) => {
      session.promptIntegrated = true;
      session.commandRunning = running;
      session.commandTracked = false;
      if (!running) mark("firstPromptMs");
    },
  });
  const modelOptions: GhosttyTerminalModelOptions = {
    backend: session.backend,
    cols: DEFAULT_COLS,
    rows: DEFAULT_ROWS,
    config: {
      scrollbackLimit: preferences.terminalScrollback,
      fgColor: rgbToInt(theme.foreground),
      bgColor: rgbToInt(theme.background),
      cursorColor: rgbToInt(theme.cursor),
      palette: theme.palette.map(rgbToInt),
      cursorStyle: preferences.terminalCursorStyle,
      cursorBlink: preferences.terminalCursorBlink,
    },
    onReply: (bytes) => {
      if (alive()) session.writer.enqueue(bytes);
    },
    onEvent: (event) => {
      if (!alive()) return;
      semanticEvents.handle(event);
      ghosttyBlocks(session.leafId)?.controller?.handle(
        event,
        session.lastCwd ?? session.initialCwd ?? "",
      );
    },
  };
  const recordOutput = () => {
    if (!alive()) return false;
    mark("firstOutputMs");
    return true;
  };
  let coreSession: TerminalCoreSession;
  try {
    coreSession = await createCore(session, modelOptions, recordOutput);
  } catch (error) {
    if (core === "native") {
      throw new NativeTerminalInitializationError(error);
    }
    throw error;
  }
  const { model, connectOutput, flushFit, setPaneVisible } = coreSession;
  if (!alive()) {
    model.dispose();
    return;
  }
  mark("modelReadyMs");
  session.model = model;
  session.setPaneVisible = setPaneVisible;
  setPaneVisible?.(session.visible);
  session.callbacks.onModel?.(model);
  if (!alive()) return;
  const blockSession = ghosttyBlocks(session.leafId);
  if (blockSession) {
    blockSession.cellHeight = () => session.surface?.cellSize().height ?? 0;
    // The shell/prompt input switch only depends on the block mode, so it runs
    // when the mode changes instead of after every PTY chunk.
    blockSession.modeEffect = () => applyBlockInputMode(session);
  }
  await blockSession?.attach(model, () => session.surface?.requestFrame());
  if (!alive()) return;

  const surfaceBaseOptions: GhosttySurfaceBaseOptions = {
    model,
    metrics,
    theme,
    cursorBlink: preferences.terminalCursorBlink,
    cursorStyle: preferences.terminalCursorStyle,
    onResize: (cols: number, rows: number) => {
      if (alive() && !connectOutput) session.ptyResize.send(cols, rows);
    },
    onFirstFrame: () => mark("firstFrameMs"),
    onFrame: () => {
      if (alive()) ghosttyBlocks(session.leafId)?.present();
    },
    onRequestFocus: () => {
      if (alive()) focusGhosttySession(session.leafId);
    },
    onOpenLink: (link) => {
      const isCurrent = () =>
        alive() && session.visible && sessions.get(session.leafId) === session;
      if (!isCurrent()) return;
      session.services.activateLink(link, {
        leafId: session.leafId,
        cwd: session.lastCwd ?? session.initialCwd ?? null,
        isCurrent,
        focus: () => {
          if (isCurrent()) focusGhosttySession(session.leafId);
        },
      });
    },
  };
  session.surfaceOptions = surfaceBaseOptions;
  let webGpuFallbackStarted = false;
  const webGpuSurfaceOptions = {
    ...surfaceBaseOptions,
    onError: (error: Error) => {
      logSurfaceError("ghostty-webgpu", error);
      if (webGpuFallbackStarted) return;
      webGpuFallbackStarted = true;
      queueMicrotask(() => {
        if (session.model === model)
          void recoverGhosttyRenderer(session, generation, error);
      });
    },
  };
  let surface: GhosttySurface | null = null;
  if (session.backend === "ghostty-webgpu" && !webGpuError) {
    try {
      surface = await WebGpuTerminalSurface.create(webGpuSurfaceOptions);
    } catch (error) {
      webGpuError = toError(error);
    }
  }
  if (!surface) {
    try {
      surface = await loadSessionRenderer(
        session,
        generation,
        () => import("@/features/terminal/ghostty/webgl/WebGlTerminalSurface"),
        (renderer) =>
          createWebGlFallbackSurface(
            session,
            generation,
            surfaceBaseOptions,
            renderer.WebGlTerminalSurface,
          ),
      );
    } catch (error) {
      const failure = toError(error);
      if (!isWebGlUnavailable(failure)) throw failure;
      surface = new TextTerminalSurface(surfaceBaseOptions);
      session.rendererError = failure.message;
      session.callbacks.onError?.(sessionFailure(session));
    }
    if (!surface) return;
  }

  if (!alive()) {
    surface.dispose();
    return;
  }
  mark("surfaceReadyMs");
  session.surface = surface;
  session.input = createGhosttyInput(session, model, surface);
  const latest = session.services.getPreferences();
  if (
    latest.terminalCursorBlink !== preferences.terminalCursorBlink ||
    latest.terminalCursorStyle !== preferences.terminalCursorStyle
  ) {
    session.surfaceOptions = surfaceBaseOptions;
    updateCursorOptions(
      session,
      latest.terminalCursorBlink,
      latest.terminalCursorStyle,
    );
  }
  if (fontSpecKey(metrics.font) !== fontSpecKey(session.font)) {
    await applySessionFont(session, session.font);
    if (!alive()) return;
  }

  if (session.visible && session.container) {
    try {
      attachGhosttySurface(session, surface);
    } catch (error) {
      if (surface.backend !== "ghostty-webgpu") throw error;
      try {
        surface = await replaceGhosttySurface(
          session,
          generation,
          session.surfaceOptions ?? surfaceBaseOptions,
        );
      } catch (fallbackError) {
        throw new Error(
          `WebGPU surface attachment failed (${toError(error).message}); WebGL fallback also failed (${toError(fallbackError).message})`,
        );
      }
      if (!surface) return;
      webGpuFallbackStarted = true;
    }
  }
  session.callbacks.onSearchReady?.(surface.searchController());

  const startCols = model.cols;
  const startRows = model.rows;
  const pty = await session.services.openPty(
    startCols,
    startRows,
    {
      native: connectOutput,
      onData: (bytes) => {
        if (recordOutput()) {
          model.write(bytes);
          ghosttyBlocks(session.leafId)?.changed();
        }
        // Dev-server addresses from live output (row 188). The native
        // output path writes straight to the model and bypasses this
        // callback, so addresses printed there are missed until the core
        // gains a feed point (integration request). A scan failure must
        // never break output delivery.
        if (session.callbacks.onDevServer) {
          try {
            session.devScanner ??= new DevServerUrlScanner();
            for (const hit of session.devScanner.push(bytes)) {
              if (session.devUrls.has(hit.url)) continue;
              if (session.devUrls.size >= MAX_DEV_SERVERS_PER_TERMINAL) break;
              session.devUrls.add(hit.url);
              session.callbacks.onDevServer({
                leafId: session.leafId,
                ptyInstance: session.pty?.id ?? null,
                url: hit.url,
                port: hit.port,
              });
            }
          } catch {
            // Output already reached the model; scanning is best-effort.
          }
        }
      },
      onExit: (code) => {
        if (!alive()) return;
        session.shellExited = true;
        session.cancelFocusRetry?.();
        session.writer.detach();
        session.writer.clear();
        session.pty = null;
        session.callbacks.onPty?.(undefined);
        session.callbacks.onExit?.(code);
      },
    },
    session.initialCwd,
    !!ghosttyBlocks(session.leafId),
    session.shell || preferences.terminalShell || undefined,
    session.tabId === undefined
      ? session.leafId
      : { leafId: session.leafId, tabId: session.tabId },
    theme,
  );
  if (!alive()) {
    await pty.detach();
    return;
  }
  if (session.shellExited) {
    await pty.detach();
    return;
  }
  mark("ptyReadyMs");
  session.pty = pty;
  session.callbacks.onPty?.(pty.id);
  flushFit?.();
  session.writer.attach(pty);
  if (
    !connectOutput &&
    (model.cols !== startCols || model.rows !== startRows)
  ) {
    session.ptyResize.send(model.cols, model.rows);
  }
  // The theme can change while fonts, WASM and the renderer load; a change
  // before the PTY was attached found no PTY to tell, so look again.
  if (JSON.stringify(readTerminalGpuTheme()) !== JSON.stringify(theme)) {
    applyThemeToSession(session);
  }
}

function createGhosttyInput(
  session: GhosttySession,
  model: GhosttyTerminalModelApi,
  surface: GhosttySurface,
): GhosttyInputController {
  const insertPromptText = (
    text: PasteSnapshot,
    source?: "paste" | "type",
  ): boolean => {
    const blocks = ghosttyBlocks(session.leafId);
    if (blocks?.getMode() !== "prompt") return false;
    blocks.paste?.(text, source);
    return true;
  };
  return new GhosttyInputController({
    model,
    input: surface.inputElement(),
    pointerTarget: surface.eventTarget(),
    cellSize: () => ({
      width: surface.cellSize().width,
      height: surface.cellSize().height,
    }),
    gridShiftY: () => surface.gridShiftY(),
    scrollSpeed: () => session.services.getPreferences().terminalScrollSpeed,
    macOptionAsAlt: () =>
      session.services.getPreferences().terminalMacOptionAsAlt,
    onData: (bytes, paste) => {
      if (
        ghosttyBlocks(session.leafId)?.getMode() === "prompt" &&
        !(bytes.length === 1 && bytes[0] === 3)
      )
        return;
      enqueueTerminalInput(session, bytes, !paste);
    },
    onKeyDown: (event) => {
      const blocks = ghosttyBlocks(session.leafId);
      return (
        blocks?.getMode() === "prompt" && (blocks.keyDown?.(event) ?? false)
      );
    },
    onText: (text) => insertPromptText(text, "type"),
    onPaste: insertPromptText,
    smartCopyPaste: () => session.services.getPreferences().smartCopyPaste,
    nativePaste: () =>
      isRemoteWorkspace() &&
      session.services.getPreferences().terminalPasteWithoutPrompt,
    // An agent in this terminal reads the clipboard's image itself on
    // Ctrl+V, so the image path is never pasted behind its back (row 71).
    agentActive: () =>
      session.pty ? session.services.isAgentActive(session.pty.id) : false,
    onPasteImage: () => session.services.pasteImage(),
    getSelection: () => surface.getSelection(),
    onCopy: (clear) => {
      const text =
        (model.selectionTextAsync && surface.getSelectionAsync()) ??
        surface.getSelection();
      if (!text) return false;
      // A failed copy keeps the selection: the next Ctrl+C must not interrupt.
      void writeTerminalClipboard(text)
        .then(() => {
          if (!clear || session.model !== model) return;
          ghosttyBlocks(session.leafId)?.controller?.clearSelection();
          model.setSelection?.(null);
        })
        .catch(session.services.showCopyFailure);
      return true;
    },
  });
}

export function focusGhosttySession(leafId: number): void {
  const session = sessions.get(leafId);
  if (session) focusSessionSurface(session, session.surface);
}

function focusSessionSurface(
  session: GhosttySession,
  surface: GhosttySurface | null,
): void {
  const blocks = ghosttyBlocks(session.leafId);
  session.cancelFocusRetry?.();
  session.cancelFocusRetry = null;
  if (blocks?.getMode() === "prompt" && blocks.focus) {
    blocks.focus();
    return;
  }
  if (!surface) return;
  surface.focus();
  const input = surface.inputElement();
  if (document.activeElement === input) return;
  // A refused focus (a hidden layer, an activating window) is retried, from a
  // chunk that only loads when it happens.
  let cancel: (() => void) | undefined;
  let cancelled = false;
  const generation = session.generation;
  session.cancelFocusRetry = () => {
    cancelled = true;
    cancel?.();
  };
  void import("./input/focusRetry").then(({ focusUntilActive }) => {
    if (!cancelled)
      cancel = focusUntilActive(
        input,
        () => surface.focus(),
        () =>
          !cancelled &&
          session.focused &&
          session.visible &&
          !session.disposed &&
          !session.shellExited &&
          !session.rendererError &&
          session.container !== null &&
          session.generation === generation &&
          session.surface === surface &&
          sessions.get(session.leafId) === session,
      );
  });
}

function applyBlockInputMode(
  session: GhosttySession,
  surface = session.surface,
): void {
  const input = surface?.inputElement();
  const blocks = ghosttyBlocks(session.leafId);
  if (!input || !blocks) return;
  const prompt = blocks.getMode() === "prompt";
  const previous = input.getAttribute("data-tyller-block-prompt");
  if (previous === String(prompt)) return;
  if (previous !== null) session.input?.cancelPendingPastes();
  input.setAttribute("data-tyller-block-prompt", String(prompt));
  surface?.setCursorEnabled(!prompt);
  if (session.visible && session.focused) focusSessionSurface(session, surface);
}

/**
 * Cell height only: a plain read of cached font metrics. The per-frame block
 * overlay needs nothing else, and unlike {@link ghosttyBlockGeometry} it forces
 * no layout.
 */
export function ghosttyBlockCellHeight(leafId: number): number {
  return sessions.get(leafId)?.surface?.cellSize().height ?? 0;
}

/**
 * Surface top edge plus cell height. Reads the bounding rect (forces layout),
 * so it is for one-off pointer hit-testing, never for per-frame work.
 */
export function ghosttyBlockGeometry(
  leafId: number,
): { top: number; height: number } | null {
  const surface = sessions.get(leafId)?.surface;
  return surface
    ? {
        top: surface.eventTarget().getBoundingClientRect().top,
        height: surface.cellSize().height,
      }
    : null;
}

function attachGhosttySurface(
  session: GhosttySession,
  surface: GhosttySurface,
): void {
  if (!session.container) return;
  surface.attach(session.container);
  surface.setVisible(true);
  surface.setFocused(session.focused);
  applyBlockInputMode(session, surface);
  if (session.focused) focusSessionSurface(session, surface);
}

function createWebGlFallbackSurface(
  session: GhosttySession,
  generation: number,
  options: GhosttySurfaceBaseOptions,
  Surface: typeof WebGlTerminalSurface,
): WebGlTerminalSurface {
  const surface = new Surface({
    ...options,
    onError: (error) => {
      queueMicrotask(() => {
        if (
          !session.disposed &&
          generation === session.generation &&
          session.surface === surface
        ) {
          reportRendererFailure(session, error);
        }
      });
    },
  });
  return surface;
}

async function recoverGhosttyRenderer(
  session: GhosttySession,
  generation: number,
  cause?: Error,
): Promise<void> {
  const failedSurface = session.surface;
  const options = session.surfaceOptions;
  if (
    session.disposed ||
    generation !== session.generation ||
    !options ||
    !session.model ||
    (cause && failedSurface?.backend !== "ghostty-webgpu")
  )
    return;
  try {
    if (!(await replaceGhosttySurface(session, generation, options))) return;
  } catch (error) {
    if (
      session.disposed ||
      generation !== session.generation ||
      session.surface !== failedSurface
    )
      return;
    const failure = toError(error);
    reportRendererFailure(
      session,
      cause
        ? new Error(
            `WebGPU failed (${cause.message}); WebGL fallback failed (${failure.message})`,
          )
        : failure,
    );
    return;
  }
  if (cause)
    console.warn(
      "[tyller] WebGPU renderer failed; preserved the live Ghostty model, PTY, and scrollback with WebGL:",
      cause.message,
    );
}

async function replaceGhosttySurface(
  session: GhosttySession,
  generation: number,
  options: GhosttySurfaceBaseOptions,
): Promise<GhosttySurface | null> {
  session.cancelFocusRetry?.();
  return loadSessionRenderer(
    session,
    generation,
    () =>
      Promise.all([
        import("@/features/terminal/ghostty/webgl/WebGlTerminalSurface"),
        import("./replaceSessionSurface"),
      ]),
    ([renderer, { replaceSessionSurface }]) => {
      const currentOptions = session.surfaceOptions ?? options;
      const fallbackFailure: { error: Error | null } = { error: null };
      const replacement = replaceSessionSurface(
        session,
        () => {
          try {
            return createWebGlFallbackSurface(
              session,
              generation,
              currentOptions,
              renderer.WebGlTerminalSurface,
            );
          } catch (error) {
            fallbackFailure.error = toError(error);
            if (!isWebGlUnavailable(fallbackFailure.error))
              throw fallbackFailure.error;
            return new TextTerminalSurface(currentOptions);
          }
        },
        (surface) => {
          if (session.visible && session.container)
            attachGhosttySurface(session, surface);
        },
        (surface) => createGhosttyInput(session, currentOptions.model, surface),
      );
      session.rendererError =
        replacement instanceof TextTerminalSurface
          ? (fallbackFailure.error?.message ??
            "WebGL2 is unavailable in this webview")
          : null;
      session.callbacks.onError?.(sessionFailure(session));
      session.callbacks.onSearchReady?.(replacement.searchController());
      return replacement;
    },
  );
}

function reportRendererFailure(session: GhosttySession, error: Error): void {
  if (session.disposed) return;
  session.cancelFocusRetry?.();
  logSurfaceError(session.surface?.backend ?? session.backend, error);
  session.rendererError = error.message;
  session.surface?.setVisible(false);
  session.surface?.detach();
  session.callbacks.onError?.(sessionFailure(session));
}

function sessionFailure(session: GhosttySession): GhosttySessionFailure | null {
  if (session.startupError)
    return { kind: "startup", message: session.startupError };
  if (session.rendererError)
    return { kind: "renderer", message: session.rendererError };
  return null;
}

function logSurfaceError(backend: GhosttyBackend, error: Error): void {
  console.error(`[tyller] ${backend} surface failed:`, error);
}

function isWebGlUnavailable(error: Error): boolean {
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
        : JSON.stringify(m ?? e) ?? String(m ?? e),
  );
}

function createStartupTimings(): GhosttyStartupTimings {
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

async function updateSessionFont(
  session: GhosttySession,
  font: TerminalFontSpec,
): Promise<void> {
  if (fontSpecKey(session.font) === fontSpecKey(font)) return;
  session.font = font;
  if (session.surface && !session.disposed)
    await applySessionFont(session, font);
}

async function applySessionFont(
  session: GhosttySession,
  font: TerminalFontSpec,
): Promise<void> {
  const generation = session.generation;
  await ensureMonoFontsLoaded();
  await document.fonts.ready;
  const metrics = await measureTerminalFont(font);
  if (
    generation !== session.generation ||
    session.disposed ||
    !session.surface ||
    fontSpecKey(session.font) !== fontSpecKey(font)
  ) {
    return;
  }
  session.surface.setFontMetrics(metrics);
  ghosttyBlocks(session.leafId)?.changed();
  if (session.surfaceOptions)
    session.surfaceOptions = { ...session.surfaceOptions, metrics };
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    for (const leafId of [...sessions.keys()]) disposeGhosttySession(leafId);
  });
}
