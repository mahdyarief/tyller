import { selectedTerminalCore } from "@/features/terminal/backend/selection";
import { disposeGhosttyBlocks, ghosttyBlocks } from "@/features/terminal/ghostty/blockSessionRegistry";
import { initializeSessionGeneration as startSessionInitialization } from "@/features/terminal/ghostty/sessionInitialization";
import { forgetLeafPresentation, setLeafPresentation } from "@/features/terminal/lib/ptyPresentation";
import type { PasteSnapshot } from "../lib/terminalClipboard";
import { focusSessionSurface, readSessionPaste } from "./ghosttySessionInput";
import {
  applyThemeToSession,
  attachGhosttySurface,
  recoverGhosttyRenderer,
  reportRendererFailure,
  updateCursorOptions,
  updateSessionFont,
} from "./ghosttySessionRenderer";
import { initializeSessionGeneration } from "./ghosttySessionStartup";
import {
  type Attachment,
  createGhosttySession,
  type GhosttyBackend,
  type GhosttySession,
  type GhosttySessionFailure,
  type GhosttySessionPreferences,
  type GhosttySessionServices,
  sessionFailure,
  toError,
} from "./ghosttySessionTypes";
import type { TerminalFontSpec } from "./gpu/terminalVisuals";
import { initializeTerminalCore } from "./initializeTerminalCore";
import { encodeTerminalSubmission, enqueueTerminalInput } from "./input/terminalInputEncoding";
import { TextTerminalSurface } from "./TextTerminalSurface";

export type { GhosttyBackend, GhosttySession, GhosttySessionFailure, GhosttySessionPreferences };
export { toError };

const sessions = new Map<number, GhosttySession>();
const textEncoder = new TextEncoder();

const startupDeps = {
  isCurrent: (session: GhosttySession) => sessions.get(session.leafId) === session,
  focusLeaf: (leafId: number) => focusGhosttySession(leafId),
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

function updatePresentation(
  session: GhosttySession,
  visible: boolean,
  focused: boolean,
) {
  const { leafId } = session;
  if (session.focused && (!visible || !focused)) session.input?.cancelPendingPastes();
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
      attachGhosttySurface(session, surface, () => sessions.get(session.leafId) === session);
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
        void recoverGhosttyRenderer(session, session.generation, () => sessions.get(session.leafId) === session);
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

export function promptImage(leafId: number, file: Blob) {
  const session = sessions.get(leafId);
  return session && readSessionPaste(session, Promise.resolve(""), file);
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
      throw new Error(`Ghostty backend changed for live leaf ${leafId}; reload is required`);
    }
    return existing;
  }
  const session = createGhosttySession(
    leafId, backend, services, initialCwd, font, blocksEnabled,
    () => sessions.get(leafId)?.pty,
  );
  sessions.set(leafId, session);
  return session;
}

function initializeSession(session: GhosttySession): Promise<void> {
  return startSessionInitialization(
    session,
    (generation) =>
      initializeTerminalCore(
        session.nativeInitFailed ? "adapted" : selectedTerminalCore(),
        (kind) => initializeSessionGeneration(session, generation, kind, startupDeps),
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

export function focusGhosttySession(leafId: number): void {
  const session = sessions.get(leafId);
  if (session) focusSessionSurface(session, session.surface, () => sessions.get(leafId) === session);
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

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    for (const leafId of [...sessions.keys()]) disposeGhosttySession(leafId);
  });
}
