import { commands } from "@/core/commands";
import { Button } from "@/ui/button";
import { CopyButton } from "@/ui/copy-button";
import { createEffect, createSignal, type Element, Show } from "solid-js";
import {
  describeState,
  ensureConnected,
  showSshLog,
  sshHosts,
  sshReadyEpochs,
  startSshState,
} from "./connections";

/** Shows the explorer on a server only while it is connected and the space's
 * folder is authorized there; otherwise the state, the reason and Connect.
 * Each new connection remounts the children, so they reload. */
export function RemoteGate(props: {
  host: string;
  root: string | null;
  children: Element;
}) {
  startSshState();
  const [authorized, setAuthorized] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const state = () => sshHosts()[props.host];
  const ready = () => state()?.state === "ready";
  const key = () =>
    `${props.host}:${sshReadyEpochs()[props.host] ?? 0}:${props.root ?? ""}`;
  createEffect(
    () => ({ ready: ready(), host: props.host, root: props.root, key: key() }),
    ({ ready, host, root, key }) => {
      if (!ready || !root) return;
      let live = true;
      commands.workspaceAuthorize(root, { kind: "ssh", host }).then(
        () => {
          if (!live) return;
          setAuthorized(key);
          setError(null);
        },
        (e) => live && setError(String(e)),
      );
      return () => {
        live = false;
      };
    },
  );
  const shown = () => {
    const current = state();
    return current
      ? describeState(current)
      : { label: "Not connected", detail: undefined, tone: undefined };
  };
  const reason = () => error() ?? shown().detail;
  const connect = () => {
    setError(null);
    ensureConnected(props.host).catch((e) => setError(String(e.message ?? e)));
  };
  return (
    <Show
      when={ready() && authorized() === key() ? key() : null}
      keyed
      fallback={
        <div class="flex h-full flex-col items-center justify-center gap-2 p-4 text-center text-[12px]">
          <div class="font-medium">SSH: {props.host}</div>
          <div class="text-muted-foreground">
            {ready() ? "Opening folder…" : shown().label}
          </div>
          <Show when={reason()}>
            <div class="max-w-full select-text break-words text-red-600 dark:text-red-400">
              {reason()}
            </div>
          </Show>
          <div class="flex flex-wrap items-center justify-center gap-2">
            <Show when={!ready() && shown().tone !== "busy"}>
              <Button size="sm" onClick={connect}>
                Connect
              </Button>
            </Show>
            <Show when={reason()}>
              <CopyButton
                text={`SSH: ${props.host}\n${shown().label}\n${reason()}`}
              />
            </Show>
            <Button
              size="sm"
              variant="outline"
              onClick={() => showSshLog(props.host)}
            >
              Show log
            </Button>
          </div>
        </div>
      }
    >
      {(_key) => props.children}
    </Show>
  );
}
