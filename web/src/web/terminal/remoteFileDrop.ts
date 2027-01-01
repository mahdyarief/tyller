import { getRemoteContext } from "@/core/remoteWorkspace";
import { remoteViewers } from "@/core/terminalControl";
import { leafAt } from "@/core/terminalSurfaceTarget";
import type { AdaptedGhosttyTerminalModel } from "@/features/terminal/ghostty/AdaptedGhosttyTerminalModel";
import { ghosttyBlocks } from "@/features/terminal/ghostty/blockSessionRegistry";
import {
  encodeTerminalPaste,
  encodeTerminalSubmission,
} from "@/features/terminal/ghostty/input/terminalInputEncoding";
import { formatDroppedPaths } from "@/features/terminal/lib/quoteShellPath";
import { toast } from "@/ui/toast";
import { createSignal } from "solid-js";
import { sendInput } from "../api";
import { terminalImage } from "./terminalImage";

type RemotePty = {
  ptyId: number;
  documentNonce: string;
  session?: string;
  model?: AdaptedGhosttyTerminalModel;
  bracketedPaste?: () => boolean;
  focus?: () => void;
  onSubmit?: (text: string) => void;
  token: number;
};

const leaves = new Map<number, RemotePty>();
const models = new Map<number, AdaptedGhosttyTerminalModel>();
const focuses = new Map<number, () => void>();
let nextToken = 0;

export function registerRemotePty(
  leafId: number,
  info: Omit<RemotePty, "token">,
): () => void {
  const token = ++nextToken;
  const prev = leaves.get(leafId);
  leaves.set(leafId, {
    ...prev,
    ...info,
    token,
    model: models.get(leafId) ?? prev?.model,
    focus: focuses.get(leafId) ?? prev?.focus,
  });
  return () => {
    const current = leaves.get(leafId);
    if (current && current.token === token) {
      leaves.delete(leafId);
      // Clean up side maps too, so a released terminal does not leak model/focus.
      // Only the owning registration may remove them; re-registration keeps its own token.
      if (models.has(leafId) && !(leaves.has(leafId))) models.delete(leafId);
      if (focuses.has(leafId) && !(leaves.has(leafId))) focuses.delete(leafId);
    }
  };
}

/** In-app drag target for /app/ terminals: pastes quoted paths into the PTY. */
export function createRemoteTerminalFileDrop() {
  const [target, setTarget] = createSignal<number | null>(null);

  function updateTarget(x: number, y: number) {
    const leaf = leafAt(x, y);
    setTarget(leaf);
    return leaf !== null;
  }
  function clearTarget() {
    setTarget(null);
  }
  function dropPath(paths: string[], x: number, y: number) {
    clearTarget();
    const leaf = leafAt(x, y);
    if (leaf === null || !paths.length) return false;
    const pty = leaves.get(leaf);
    if (!pty) return false;
    // Remote shells are server-side; quote for POSIX. (Windows remote shells
    // would need shell detection; none exist today.)
    const text = formatDroppedPaths(paths, "posix");
    const model = pty.model ?? models.get(leaf);
    const bracketedPaste = model?.mode(2004) ?? false;
    const encoded = encodeTerminalPaste(text, bracketedPaste);
    const bytes = new TextEncoder().encode(encoded);
    void sendInput(pty.ptyId, bytes, pty.documentNonce, pty.session).catch(
      (error: unknown) => {
        toast.error(String(error));
      },
    );
    focusRemoteTerminal(leaf);
    return true;
  }
  return { target, updateTarget, dropPath, clearTarget };
}

export function setRemotePtyModel(
  leafId: number,
  model: AdaptedGhosttyTerminalModel,
): void {
  models.set(leafId, model);
  const pty = leaves.get(leafId);
  if (pty) pty.model = model;
}

export function setRemotePtyFocus(leafId: number, focus: () => void): void {
  focuses.set(leafId, focus);
  const pty = leaves.get(leafId);
  if (pty) pty.focus = focus;
}

export function focusRemoteTerminal(leafId: number): void {
  const focus = focuses.get(leafId) ?? leaves.get(leafId)?.focus;
  focus?.();
}

export function hasRemotePty(leafId: number): boolean {
  return leaves.has(leafId);
}

export function remoteTextReady(leafId: number): boolean {
  const pty = leaves.get(leafId);
  if (!pty) return false;
  if (ghosttyBlocks(leafId)?.getMode() === "prompt") return false;
  const model = pty.model ?? models.get(leafId);
  return model?.mode(2004) === true;
}

export function pasteRemoteCommand(leafId: number, text: string): boolean {
  if (!remoteTextReady(leafId)) return false;
  const pty = leaves.get(leafId);
  if (!pty) return false;
  const data = encodeTerminalPaste(text, true);
  void sendInput(
    pty.ptyId,
    new TextEncoder().encode(data),
    pty.documentNonce,
    pty.session,
  ).catch((error: unknown) => {
    toast.error(String(error));
  });
  return true;
}

export function submitRemoteCommand(leafId: number, text: string): void {
  const pty = leaves.get(leafId);
  if (!pty) return;
  const model = pty.model ?? models.get(leafId);
  const bracketedPaste = model?.mode(2004) ?? false;
  const data = encodeTerminalSubmission(text, bracketedPaste);
  // Before the command is sent, like submitToGhosttySession: later it would
  // name the next block.
  const blocks = ghosttyBlocks(leafId);
  if (blocks) {
    blocks.everSubmitted = true;
    blocks.controller?.submitted(text);
    blocks.changed();
  }
  void sendInput(
    pty.ptyId,
    new TextEncoder().encode(data),
    pty.documentNonce,
    pty.session,
  ).catch((error: unknown) => {
    toast.error(String(error));
  });
}

export function interruptRemoteCommand(leafId: number): void {
  const pty = leaves.get(leafId);
  if (!pty) return;
  void sendInput(
    pty.ptyId,
    new Uint8Array([3]),
    pty.documentNonce,
    pty.session,
  ).catch((error: unknown) => {
    toast.error(String(error));
  });
}

/** Bind the clipboard gesture before a permission dialog or conversion. */
export function remotePromptTarget(leaf: number) {
  const target = leaves.get(leaf);
  const context = getRemoteContext();
  if (!target?.session || remoteViewers.has(target.ptyId) || !context?.grant.input || target.session !== context.session.id ||
      target.documentNonce !== context.documentNonce) return;
  const { session, ptyId, documentNonce } = target;
  const current = () => !remoteViewers.has(ptyId) && leaves.get(leaf) === target && getRemoteContext() === context &&
    context.grant.input && context.session.id === session && context.documentNonce === documentNonce;
  return {
    current,
    image: (file: Blob) => terminalImage(file, ptyId, documentNonce, session, current),
  };
}
