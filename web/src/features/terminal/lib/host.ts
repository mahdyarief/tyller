import { commands } from "@/core/commands";
import { hasFullAccess, isRemoteWorkspace } from "@/core/remoteWorkspace";
import { invoke } from "@tauri-apps/api/core";

/** What Settings shows about the terminal host (Phase 5, Task 5.6). */
export type HostStatus = {
  enabled: boolean;
  running: boolean;
  version: string | null;
  instance: string | null;
  shells: number;
  reason: string | null;
};

/** A shell the host holds that no window is showing (Task 5.2). */
export type DetachedShell = {
  id: number;
  cwd: string | null;
  title: string | null;
  agent: string | null;
  startedMs: number;
  activity: "running" | "unknown";
  instance: string;
};

export const hostStatus = () => commands.hostStatus();

export const setHostEnabled = (enabled: boolean) =>
  commands.hostSetEnabled(enabled);

export const hostStopAll = () => commands.hostStopAll();

export const hostDetached = (): Promise<DetachedShell[]> =>
  isRemoteWorkspace() && !hasFullAccess()
    ? Promise.resolve([])
    : commands.hostDetached();

export const hostStopDetached = (shell: DetachedShell) =>
  isRemoteWorkspace() && !hasFullAccess()
    ? Promise.reject(new Error("stopping detached terminals needs full access"))
    : commands.hostStopDetached(shell.id, shell.startedMs, shell.instance);

export const hostStopAllDetached = (shells: readonly DetachedShell[]) =>
  isRemoteWorkspace() && !hasFullAccess()
    ? Promise.reject(new Error("stopping detached terminals needs full access"))
    : commands.hostStopAllDetached(
        shells.map(({ id, startedMs, instance }) => ({
          id,
          startedMs,
          instance,
        })),
      );

const MAX_INSTANCE_LENGTH = 256;

/** A detached shell must carry the exact host identity the backend verifies. */
export function isReattachableDetachedShell(shell: DetachedShell): boolean {
  return (
    Number.isSafeInteger(shell.id) &&
    shell.id >= 0 &&
    Number.isSafeInteger(shell.startedMs) &&
    shell.startedMs > 0 &&
    shell.instance.length > 0 &&
    shell.instance.length <= MAX_INSTANCE_LENGTH &&
    !/[\s\u0000-\u001f\u007f]/.test(shell.instance)
  );
}

export function detachedShellKey(shell: DetachedShell): string {
  return `${shell.instance}:${shell.id}:${shell.startedMs}`;
}

// One reattach per detached shell: a second request while in flight or after
// success would attach the same PTY twice. Failed attempts stay retryable.
const reattachment = new Map<string, Promise<number>>();

export function hostReattachDetached(
  shell: DetachedShell,
  spaceId: string | null = null,
): Promise<number> {
  if (isRemoteWorkspace() && !hasFullAccess())
    return Promise.reject(
      new Error("reattaching detached terminals needs full access"),
    );
  if (!isReattachableDetachedShell(shell))
    return Promise.reject(new Error("invalid detached shell identity"));
  const key = detachedShellKey(shell);
  const existing = reattachment.get(key);
  if (existing) return existing;
  const pending = (
    isRemoteWorkspace()
      ? invoke<number>("host_reattach_detached", {
          id: shell.id,
          startedMs: shell.startedMs,
          instance: shell.instance,
          spaceId,
        })
      : commands.hostReattachDetached(shell.id, shell.startedMs, shell.instance)
  ).catch((error) => {
    reattachment.delete(key);
    throw error;
  });
  reattachment.set(key, pending);
  return pending;
}

/** What the Settings row shows about the host. */
export type HostRowState =
  | { kind: "loading" }
  | { kind: "ok"; status: HostStatus }
  | { kind: "error"; message: string };

/** The row tells a failed or refused read apart from a build with no host. */
export function hostRowText(state: HostRowState): string {
  switch (state.kind) {
    case "loading":
      return "";
    case "error":
      return `couldn't read status: ${state.message}`;
    case "ok": {
      const { status } = state;
      if (status.running) {
        return `${status.shells} running${status.version ? ` · v${status.version}` : ""}`;
      }
      return status.reason ?? "not running";
    }
  }
}
