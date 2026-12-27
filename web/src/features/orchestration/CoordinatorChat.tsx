import { PolicyPanel } from "./coordinator-chat/Policy";
import { keyedTopic } from "@/core/keyedTopic";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import * as state from "@/core/state";
import { Button } from "@/ui/button";
import {
  createSignal,
  createEffect,
  For,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import { EngineSelector, name } from "./coordinator-chat/Engine";
import { errorText, newRequestId } from "./approveGroup";
import { WakeSettings } from "./coordinator-chat/Wake";
import { HistoryRow } from "./coordinator-chat/HistoryRow";
import { Icon } from "@/ui/icon";
import { Settings01Icon } from "@hugeicons/core-free-icons";
import type { Element } from "solid-js";
import type { WorkerSession } from "./WorkerPanel";
import { latest, prepend, rows, turnStatus } from "./coordinator-chat/history";
import type {
  ChatChanged,
  WakeStatus_Serialize,
  ChatEngine,
  ChatSnapshot_Serialize,
  ChatPage_Serialize,
} from "@/core/bindings";
import {
  commands,
  type ChatAction,
  type ChatReply_Serialize,
} from "@/core/bindings";

export interface CoordinatorChatProps {
  session?: WorkerSession;
  controls?: () => Element;
  focused?: number;
  toggleTasks?: () => void;
  openTerminal?: () => void;
  spaceId: string;
  activationEpoch: number;
}

export function chatRequest(
  scope: CoordinatorChatProps,
  action: ChatAction,
): Promise<ChatReply_Serialize> {
  return commands.coordinatorChat({
    spaceId: scope.spaceId,
    activationEpoch: scope.activationEpoch,
    action,
  });
}

type Snapshot = ChatSnapshot_Serialize;
type Send = Extract<ChatAction, { kind: "sendMessage" }>;

export function CoordinatorChat(props: CoordinatorChatProps) {
  return (
    <Show keyed when={JSON.stringify([props.spaceId, props.activationEpoch])}>
      {(_key: string) => <Conversation {...props} />}
    </Show>
  );
}

function Conversation(props: CoordinatorChatProps) {
  const scope = untrack(() => ({
    spaceId: props.spaceId,
    activationEpoch: props.activationEpoch,
  }));
  const remote = isRemoteWorkspace();
  const connection = state.useStateStreamToken();
  const topic = keyedTopic(
    () => scope.spaceId,
    (id) => state.useTopic(`chat:${id}`) as { value?: ChatChanged },
  );
  const [snapshot, setSnapshot] = createSignal<Snapshot>();
  const [wake, setWake] = createSignal<WakeStatus_Serialize>();
  const [catalog, setCatalog] = createSignal<ChatEngine[]>([]);
  const [manager, setManager] = createSignal(false);
  const [history, setHistory] = createSignal<ChatPage_Serialize>({
    records: [],
    nextBefore: null,
  });
  const [ready, setReady] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const [paging, setPaging] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const [draft, setDraft] = createSignal("");
  const [retry, setRetry] = createSignal<Send>();
  const [busy, setBusy] = createSignal(false);
  let pending = false;
  let disposed = false;
  let fetching = false;
  let again = false;
  let serial = 0;
  let log: HTMLDivElement | undefined;
  onCleanup(() => {
    disposed = true;
    serial++;
  });
  const active = () => !!connection() && ready() && !failed();
  const change = () => topic()?.value;
  function refresh() {
    if (disposed || !connection()) return;
    if (fetching) {
      again = true;
      return;
    }
    void load();
  }
  async function load() {
    fetching = true;
    const id = ++serial;
    try {
      const result = await chatRequest(scope, { kind: "snapshot" });
      if (id !== serial) return;
      if (result.kind !== "snapshot") throw Error();
      const next = result.snapshot;
      const hint = change();
      const floor = Math.max(
        snapshot()?.change.revision ?? 0,
        hint?.activationEpoch === scope.activationEpoch ? hint.revision : 0,
      );
      if (
        next.change.activationEpoch !== scope.activationEpoch ||
        next.change.revision < floor
      )
        throw Error();
      const follow =
        !log || log.scrollHeight - log.scrollTop - log.clientHeight < 32;
      setHistory((old) => latest(old, next.page));
      if (next.state === "awaitingApproval" && snapshot()?.state !== next.state && result.policy_access) setSettings(true);
      setSnapshot(next);
      setWake(result.wake ?? undefined);
      setCatalog(result.engines ?? []);
      setManager(result.policy_access === true);
      setReady(true);
      setFailed(false);
      if (follow)
        queueMicrotask(() => {
          if (log) log.scrollTop = log.scrollHeight;
        });
    } catch {
      if (id === serial && !again) setFailed(true);
    } finally {
      if (id === serial) {
        fetching = false;
        if (again) {
          again = false;
          refresh();
        }
      }
    }
  }
  createEffect(connection, () => {
    serial++;
    fetching = false;
    again = false;
    setReady(false);
    if (remote) {
      setSnapshot(undefined);
      setHistory({ records: [], nextBefore: null });
    }
    refresh();
  });
  createEffect(
    () => [change()?.activationEpoch, change()?.revision, change()?.generation],
    ([epoch, revision]) => {
      if (
        epoch === scope.activationEpoch &&
        (revision ?? 0) > (snapshot()?.change.revision ?? -1)
      )
        refresh();
    },
  );
  async function older() {
    const before = history().nextBefore;
    if (before === null || paging() || !active()) return;
    const token = connection();
    setPaging(true);
    setNotice("");
    try {
      const result = await chatRequest(scope, { kind: "page", before });
      if (disposed || token !== connection() || !active()) return;
      if (result.kind !== "page") throw Error();
      const height = log?.scrollHeight ?? 0;
      setHistory((old) => prepend(old, result.page, before));
      queueMicrotask(() => {
        if (log) log.scrollTop += log.scrollHeight - height;
      });
    } catch {
      setNotice("Could not load earlier messages. Try again.");
    } finally {
      setPaging(false);
    }
  }
  async function archive() {
    if (remote || pending || !active()) return;
    pending = true;
    setBusy(true);
    try {
      const result = await chatRequest(scope, { kind: "archive" });
      if (result.kind !== "archived") throw Error();
      setNotice("Saved a private copy in " + result.path);
    } catch {
      setNotice("Could not archive this chat.");
    } finally {
      pending = false;
      setBusy(false);
    }
  }
  const writable = () => snapshot() && !snapshot()?.readOnly;
  const canSend = () => writable() && snapshot()?.canAssign === true;
  const canStop = () =>
    writable() && snapshot()?.canStop === true && snapshot()?.activeTurn;
  const tooLong = () => new TextEncoder().encode(draft()).length > 32768;
  const stale = () =>
    retry() && retry()?.generation !== snapshot()?.change.generation;
  const enabled = () =>
    active() &&
    !busy() &&
    snapshot()?.available &&
    !stale() &&
    !!draft().trim() &&
    !tooLong();
  async function mutate(stop: boolean) {
    const current = snapshot();
    if (pending || !current || !active()) return;
    const generation = current.change.generation;
    let action: Send | Extract<ChatAction, { kind: "stop" }>;
    if (stop) {
      if (!canStop() || !current.activeTurn) return;
      action = { kind: "stop", turn: current.activeTurn, generation };
    } else {
      if (!canSend() || !enabled()) return;
      action = retry() ?? {
        kind: "sendMessage",
        request: newRequestId(),
        text: draft(),
        generation,
      };
    }
    pending = true;
    setBusy(true);
    setNotice("");
    try {
      const result = await chatRequest(scope, action);
      if (disposed) return;
      if (action.kind === "sendMessage") {
        if (result.kind !== "accepted" || result.request !== action.request)
          throw Error();
        setDraft("");
        setRetry(undefined);
      } else if (result.kind !== "changed") throw Error();
    } catch {
      if (action.kind === "sendMessage") setRetry(action);
      else setNotice("Stop was not confirmed. Check the turn status.");
    } finally {
      pending = false;
      setBusy(false);
      refresh();
    }
  }
  const [settings, setSettings] = createSignal(false);
  let composer: HTMLTextAreaElement | undefined;
  createEffect(() => (canSend() && snapshot()?.available && (props.focused ?? 1)), (focus) => {
    if (focus) queueMicrotask(() => {
      composer?.focus({ preventScroll: true });
      if (log) log.scrollTop = log.scrollHeight;
    });
  });
  return (
    <section aria-label="Space chat" class="flex h-full min-h-0 min-w-0 flex-col gap-2 overflow-hidden bg-koma-panel p-3 text-xs text-koma-fg">
      <header class="flex flex-wrap items-center gap-2">
        <strong class="mr-auto">Coordinator</strong>
        <Show when={props.toggleTasks}>
          <Button variant="ghost" size="sm" onClick={() => props.toggleTasks?.()}>Agents &amp; tasks</Button>
        </Show>
        <Show when={canStop()}>
          <Button
            variant="outline"
            disabled={!active() || busy()}
            onClick={() => void mutate(true)}
          >
            Stop
          </Button>
        </Show>
        <Show when={props.controls || (snapshot()?.available && (wake() || manager())) || wake()?.enabled}>
          <Button variant="ghost" size="icon-sm" aria-label="Chat settings"
            aria-expanded={settings() ? "true" : "false"} onClick={() => setSettings(!settings())}>
            <Icon icon={Settings01Icon} size={16} />
          </Button>
        </Show>
      </header>
      <Show when={settings()}>
        <div class="max-h-[50%] min-w-0 space-y-2 overflow-auto rounded-lg border border-koma-border p-3">
          <Show when={active() && (snapshot()?.available || wake()?.enabled) && wake()}>
            {(status) => (
              <WakeSettings
                status={status()}
                generation={snapshot()!.change.generation}
                disabled={!writable() || busy()}
                canAssign={!!canSend() && !!snapshot()?.available}
                tasks={props.session?.catalog()?.tasks}
                request={(action) => chatRequest(scope, action)}
                refresh={refresh}
              />
            )}
          </Show>
          <Show when={active() && manager() && writable() && snapshot()?.available && snapshot()}>
            {(current) => (
              <PolicyPanel
                snapshot={current()}
                request={(action) => chatRequest(scope, action)}
              />
            )}
          </Show>
          {props.controls?.()}
        </div>
      </Show>
      <Show when={props.session?.error?.()}>
        {(error) => <p role="alert">{errorText(error())}</p>}
      </Show>
      <Show when={!active()}>
        <div aria-live="polite">
          {!connection()
            ? "Disconnected. Waiting to reconnect…"
            : failed()
              ? "Chat unavailable."
              : "Loading chat…"}
        </div>
        <Show when={failed() && connection()}>
          <Button variant="outline" onClick={refresh}>
            Retry
          </Button>
        </Show>
      </Show>
      <Show when={snapshot()}>
        {(current) => (
          <>
            <Show when={!current().available}>
              <p role="status">
                {name(current().engine)} is unavailable.{" "}
                Chat requires the verified launcher on Linux x64 with{" "}
                {current().engine === "codex"
                  ? "Codex 0.180.0 and its code-mode host"
                  : "Claude Code 2.1.358"}.
                Restart Tyller after installation or switch to another available engine.
                {" "}You can still read history and use the manual terminal coordinator.
              </p>
              <Show when={props.openTerminal}>
                <Button variant="outline" onClick={() => { setSettings(true); queueMicrotask(() => props.openTerminal?.()); }}>Open terminal coordinator</Button>
              </Show>
            </Show>
            <Show when={current().available && current().cliOnly}>
              <p role="status">
                CLI restrictions only. The host sandbox is unavailable. Shell, file edits and
                approval prompts are disabled. Only Tyller tools are connected.
              </p>
            </Show>
            <Show when={current().readOnly}>
              <p role="alert">
                Chat history needs repair. This chat is read-only.
              </p>
            </Show>
            <Show when={current().storageWarning}>
              <p role="alert">Chat storage is nearly full.</p>
              <Show when={!remote}>
                <Button
                  variant="outline"
                  disabled={busy() || !active()}
                  onClick={() => void archive()}
                >
                  Archive a local copy
                </Button>
              </Show>
            </Show>
            <div
              ref={log}
              role="log"
              aria-label="Chat history"
              aria-live="off"
              class="min-h-0 min-w-0 flex-1 select-text overflow-y-auto [overflow-anchor:none]"
            >
              <Show when={history().nextBefore !== null}>
                <Button
                  variant="ghost"
                  disabled={paging() || !active()}
                  onClick={() => void older()}
                >
                  Load earlier messages
                </Button>
              </Show>
              <For
                each={rows(history().records)}
                keyed={(r) => r.seq}
                fallback={<p class="text-koma-dim">Send a message to start coordinating this Space.</p>}
              >
                {(row) => <HistoryRow row={row()} session={props.session} />}
              </For>
              <Show when={!history().records.some(r => r.item.kind === "turn" && (!current().activeTurn || r.turn === current().activeTurn)) && current().state}>
                {(state) => <p role="status">{turnStatus[state()]}</p>}
              </Show>
            </div>
            <Show when={notice()}>
              <p role="alert">{notice()}</p>
            </Show>
            <Show when={canSend() && current().available}>
              <textarea ref={composer}
                aria-label="Message coordinator"
                rows={3}
                class="max-h-32 w-full shrink-0 resize-none rounded-lg border border-koma-border bg-transparent p-3 text-xs placeholder:text-xs"
                placeholder="Message coordinator…"
                value={draft()}
                readonly={busy() || !!retry()}
                onInput={(e) => setDraft(e.currentTarget.value)}
              />
              <Show when={tooLong()}>
                <p role="alert">Message exceeds 32 KiB.</p>
              </Show>
              <Show when={retry()}>
                <p role="alert">
                  Delivery uncertain. Check history before retrying.
                  {stale()
                    ? " The engine changed. This message cannot be retried."
                    : ""}
                </p>
                <Button
                  variant="ghost"
                  disabled={busy()}
                  onClick={() => {
                    setRetry(undefined);
                    setDraft("");
                  }}
                >
                  Discard draft
                </Button>
              </Show>
            </Show>
            <div class="flex flex-wrap items-center justify-between gap-2">
              <Show when={active() && snapshot()}>
                {(current) => (
                  <EngineSelector
                    catalog={catalog()}
                    snapshot={current()}
                    disabled={busy()}
                    request={(action) => chatRequest(scope, action)}
                    refresh={refresh}
                  />
                )}
              </Show>
              <Show when={canSend() && current().available}>
                <Button disabled={!enabled()} onClick={() => void mutate(false)}>
                  {retry() ? "Retry message" : "Send"}
                </Button>
              </Show>
            </div>
          </>
        )}
      </Show>
    </section>
  );
}
