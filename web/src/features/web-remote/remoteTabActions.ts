import { createEffect } from "solid-js";

/**
 * A tab action the process performed on the monitor's behalf. Ported from
 * React remoteTabActions.ts. `listen` is injected so this module imports
 * no Tauri API; the desktop shell passes the real listener.
 */
export type RemoteWindowTabAction =
  | { action: "new"; spaceId: string; mode: string; tabId: number }
  | { action: "close"; tabId: number };

export type RemoteTabActionHandlers = {
  openTab: (spaceId: string, mode: string, tabId: number) => void;
  closeTab: (tabId: number) => void;
};

type ListenFn = (
  event: string,
  callback: (payload: RemoteWindowTabAction) => void,
) => Promise<() => void>;

/** Subscribes for the lifetime of the current Solid owner. */
export function createRemoteTabActions(
  handlers: RemoteTabActionHandlers,
  listen: ListenFn,
): void {
  let unlisten: (() => void) | null = null;
  let disposed = false;
  createEffect(() => listen, () => {
    void listen("remote:tab-action", (action) => {
      if (action.action === "new") {
        handlers.openTab(action.spaceId, action.mode, action.tabId);
      } else {
        handlers.closeTab(action.tabId);
      }
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  });
}
