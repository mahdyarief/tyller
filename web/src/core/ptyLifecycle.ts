// I-owned TS facade for the Phase 1 PTY lifecycle (brief §Frozen contract).
// Generated bindings (bindings.ts) carry the wire types once regenerated;
// this file exposes the branded shapes the terminal bridge consumes and
// rejects with typed LifecycleError objects. Wire ids crossing JSON stay
// strings; app PtyId is a checked u32 number. No JS-number casts of wire ids.

import type { OpaqueId } from "@/features/terminal/lib/ptyLifecycleSeam";
import { invoke } from "@tauri-apps/api/core";

export type { OpaqueId };

export type PaneKey = { spaceId: OpaqueId; paneId: OpaqueId };
export type Target = {
  pane: PaneKey;
  hostId: OpaqueId;
  sessionId: OpaqueId;
  ptyInstance: OpaqueId;
  ptyId: number;
};
export type Attachment = { target: Target; viewId: OpaqueId };
export type Stamp = { bootId: OpaqueId; rev: string };
export type PaneStatus = "new" | "available" | "disconnected";
export type PaneProjection = {
  pane: PaneKey;
  tabId: number;
  leafId: number;
  target: Target | null;
  status: PaneStatus;
};
export type WorkspaceProjection = { stamp: Stamp; panes: readonly PaneProjection[] };

export type LifecycleErrorCode =
  | "revisionConflict"
  | "invalidStore"
  | "unsupportedVersion"
  | "io"
  | "forbidden"
  | "disconnected"
  | "staleInstance"
  | "unknownView"
  | "unsupported"
  | "protocolMismatch";
export type LifecycleError = {
  code: LifecycleErrorCode;
  message: string;
  current: Stamp | null;
};

export type OpenViewRequest = {
  base: Stamp;
  pane: PaneKey;
  cols: number;
  rows: number;
  cwd: string | null;
  workspace: unknown;
  blocks: boolean | null;
  shell: string | null;
  presentation: unknown;
  colors: unknown;
};

const CODES: LifecycleErrorCode[] = [
  "revisionConflict",
  "invalidStore",
  "unsupportedVersion",
  "io",
  "forbidden",
  "disconnected",
  "staleInstance",
  "unknownView",
  "unsupported",
  "protocolMismatch",
];

export function asLifecycleError(error: unknown): LifecycleError {
  if (typeof error === "object" && error !== null) {
    const e = error as Record<string, unknown>;
    const code = e.code;
    if (typeof code === "string" && (CODES as string[]).includes(code)) {
      return {
        code: code as LifecycleErrorCode,
        message: typeof e.message === "string" ? e.message : "lifecycle error",
        current: (e.current as Stamp | null) ?? null,
      };
    }
  }
  return {
    code: "io",
    message: typeof error === "string" ? error : "lifecycle error",
    current: null,
  };
}

async function call<T>(command: string, args: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw asLifecycleError(error);
  }
}

export function ptyAttach(target: Target): Promise<Attachment> {
  return call<Attachment>("pty_attach", { target });
}
export function ptyDetach(attachment: Attachment): Promise<void> {
  return call<void>("pty_detach", { attachment });
}
export function ptyStop(attachment: Attachment): Promise<void> {
  return call<void>("pty_stop", { attachment });
}
export function openView(request: OpenViewRequest): Promise<Attachment> {
  return call<Attachment>("pty_open_view", { request });
}
export function ptyReconcile(): Promise<PaneProjection[]> {
  return call<PaneProjection[]>("pty_reconcile", {});
}

export const ptyLifecycle = {
  attach: ptyAttach,
  detach: ptyDetach,
  stop: ptyStop,
  openView,
};
