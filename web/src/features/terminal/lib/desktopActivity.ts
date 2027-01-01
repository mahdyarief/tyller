import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createEffect } from "solid-js";
import type { TerminalActivityState } from "./terminalActivity";

type Attention = { ptyId: number; kind: string; title?: string; body: string };

const panes = new Map<number, TerminalActivityState>();
let off: Promise<() => void>[] | undefined;

/** The PTY reader has already filtered agent attention and replay. */
export function watchDesktopActivity(
  id: () => number | undefined,
  activity: TerminalActivityState,
) {
  if (!isTauri()) return;
  createEffect(id, (pty) => {
    if (pty === undefined) return;
    panes.set(pty, activity);
    off ??= [
      listen<Attention>("tyller:terminal-notification", ({ payload }) => {
        const message =
          payload.kind === "bell"
            ? "Bell"
            : [payload.title, payload.body].filter(Boolean).join(" · ");
        panes.get(payload.ptyId)?.notify(message);
      }),
      listen<[number, string]>(
        "tyller:terminal-progress",
        ({ payload: [key, value] }) => {
          panes.get(key)?.reportProgress(value);
        },
      ),
    ].map((pending) => pending.catch(() => () => {}));
    return () => {
      if (panes.get(pty) === activity) panes.delete(pty);
      activity.reset();
      if (panes.size) return;
      for (const event of off ?? []) void event.then((remove) => remove());
      off = undefined;
    };
  });
}
