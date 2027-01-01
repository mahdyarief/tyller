import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { ghosttyBlocks } from "@/features/terminal/ghostty/blockSessionRegistry";
import { type PasteSnapshot, writeTerminalClipboard } from "../lib/terminalClipboard";
import type { GhosttySession, GhosttySurface } from "./ghosttySessionTypes";
import type { GhosttyTerminalModelApi } from "./ghosttyTerminalModel";
import { GhosttyInputController } from "./input/GhosttyInputController";
import { imageReads } from "./input/PasteQueue";
import { enqueueTerminalInput } from "./input/terminalInputEncoding";

export function createGhosttyInput(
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
    acceptsClipboardImage: () => Boolean(session.services.localClipboard && session.pty &&
      session.services.acceptsClipboardImage?.(session.pty.id)),
    onPasteImage: (text, file) => readSessionPaste(session, text, file),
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

export function focusSessionSurface(
  session: GhosttySession,
  surface: GhosttySurface | null,
  isCurrent: () => boolean,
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
    if (!cancelled) {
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
          isCurrent(),
      );
    }
  });
}

export function applyBlockInputMode(
  session: GhosttySession,
  isCurrent: () => boolean,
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
  if (session.visible && session.focused) focusSessionSurface(session, surface, isCurrent);
}

export function readSessionPaste(
  session: GhosttySession,
  text: Promise<string | null>,
  file?: Blob,
): Promise<string | null> {
  const { pty, input, model } = session;
  const current = () =>
    session.pty === pty &&
    session.input === input &&
    session.model === model &&
    session.focused &&
    !session.shellExited;
  const read: Promise<string | null> = text.then(async (value) => {
    if (value !== "") return value;
    if (!pty || !current()) return null;
    imageReads.add(read);
    const path = await session.services.pasteImage(pty.id, file);
    return current() ? path : null;
  });
  return read;
}
