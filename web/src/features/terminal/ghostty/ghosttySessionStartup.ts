import { ensureMonoFontsLoaded } from "@/core/fonts";
import { KittyClipboard } from "@/core/oscClipboard";
import type { TerminalCoreKind } from "@/features/terminal/backend/selection";
import { ghosttyBlocks } from "@/features/terminal/ghostty/blockSessionRegistry";
import { loadSessionRenderer } from "@/features/terminal/ghostty/loadSessionRenderer";
import {
  DevServerUrlScanner,
  MAX_DEV_SERVERS_PER_TERMINAL,
} from "@/features/terminal/lib/devServers";
import { LatestClipboardWrite } from "@/features/terminal/lib/LatestClipboardWrite";
import { writeTerminalClipboard } from "../lib/terminalClipboard";
import { loadAdaptedCore } from "./adaptedCore";
import { GhosttySemanticEventRouter } from "./core/GhosttySemanticEventRouter";
import { applyBlockInputMode, createGhosttyInput } from "./ghosttySessionInput";
import {
  applySessionFont,
  applyThemeToSession,
  attachGhosttySurface,
  createWebGlFallbackSurface,
  recoverGhosttyRenderer,
  replaceGhosttySurface,
  updateCursorOptions,
} from "./ghosttySessionRenderer";
import {
  createStartupTimings,
  DEFAULT_COLS,
  DEFAULT_ROWS,
  type GhosttySession,
  type GhosttyStartupTimings,
  type GhosttySurface,
  type GhosttySurfaceBaseOptions,
  isWebGlUnavailable,
  logSurfaceError,
  sessionFailure,
  toError,
} from "./ghosttySessionTypes";
import type { GhosttyTerminalModelOptions } from "./ghosttyTerminalModel";
import {
  fontSpecKey,
  measureTerminalFont,
  readTerminalGpuTheme,
  rgbToInt,
} from "./gpu/terminalVisuals";
import { NativeTerminalInitializationError } from "./initializeTerminalCore";
import { TextTerminalSurface } from "./TextTerminalSurface";
import type { TerminalCoreSession } from "./terminalCoreSession";

const oscClipboard = new LatestClipboardWrite(writeTerminalClipboard);

export interface SessionStartupDeps {
  readonly isCurrent: (session: GhosttySession) => boolean;
  readonly focusLeaf: (leafId: number) => void;
}

export async function initializeSessionGeneration(
  session: GhosttySession,
  generation: number,
  core: TerminalCoreKind,
  deps: SessionStartupDeps,
): Promise<void> {
  const isCurrent = () => deps.isCurrent(session);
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
  const rendererPromise = (async () => {
    if (session.backend === "ghostty-webgpu") {
      try {
        const [runtime, surface] = await Promise.all([
          import("./gpu/WebGpuTerminalRuntime"),
          import("./gpu/WebGpuTerminalSurface"),
        ]);
        await runtime.getWebGpuTerminalRuntime();
        mark("gpuReadyMs");
        return surface.WebGpuTerminalSurface;
      } catch (error) {
        logSurfaceError("ghostty-webgpu", toError(error));
      }
    }
    mark("gpuReadyMs");
  })();
  const [metrics, createCore, blockModule, WebGpuTerminalSurface] =
    await Promise.all([
      metricsPromise,
      coreReady,
      session.blocksEnabled ? import("./ghosttyBlockSessions") : undefined,
      rendererPromise,
    ]);
  if (!alive()) return;
  blockModule?.ensureGhosttyBlocks(session.leafId).setVisible(session.visible);

  const semanticEvents = new GhosttySemanticEventRouter({
    onTitle: (title) => session.callbacks.onTitle?.(title),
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
    blockSession.modeEffect = () => applyBlockInputMode(session, isCurrent);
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
      if (alive()) deps.focusLeaf(session.leafId);
    },
    onOpenLink: (link) => {
      const isCurrent = () =>
        alive() && session.visible && deps.isCurrent(session);
      if (!isCurrent()) return;
      session.services.activateLink(link, {
        leafId: session.leafId,
        cwd: session.lastCwd ?? session.initialCwd ?? null,
        isCurrent,
        focus: () => {
          if (isCurrent()) deps.focusLeaf(session.leafId);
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
          void recoverGhosttyRenderer(session, generation, isCurrent, error);
      });
    },
  };
  let surface: GhosttySurface | null = null;
  if (session.backend === "ghostty-webgpu" && WebGpuTerminalSurface) {
    try {
      surface = await WebGpuTerminalSurface.create(webGpuSurfaceOptions);
    } catch (error) {
      logSurfaceError("ghostty-webgpu", toError(error));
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
      attachGhosttySurface(session, surface, isCurrent);
    } catch (error) {
      if (surface.backend !== "ghostty-webgpu") throw error;
      try {
        surface = await replaceGhosttySurface(
          session,
          generation,
          session.surfaceOptions ?? surfaceBaseOptions,
          isCurrent,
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

  const kitty = core === "native" ? null : new KittyClipboard();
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
          if (session.focused && session.visible)
            kitty?.push(bytes, (value) => oscClipboard.enqueue(value));
          else kitty?.reset();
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
