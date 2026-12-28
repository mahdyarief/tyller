import type { ChatAccess_Serialize, ChatAction, ChatChanged, ChatPage_Serialize, ChatSnapshot_Serialize, WakeStatus_Serialize } from "@/core/bindings";
import { keyedTopic } from "@/core/keyedTopic";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import * as state from "@/core/state";
import { Button } from "@/ui/button";
import { ImageFilePicker } from "@/ui/image-file-picker";
import { createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import { DecisionSlot } from "./ApprovalBar";
import { errorText, newRequestId } from "./approveGroup";
import { latestActivity, QueueHint } from "./coordinator-chat/Activity";
import { Announcement } from "./coordinator-chat/Announcement";
import { intake } from "./coordinator-chat/attachments/intake";
import { ImageStrip } from "./coordinator-chat/attachments/Photo";
import { ChatSettings, type Controls } from "./coordinator-chat/ChatSettings";
import { DeliveryNotice, MessageButton, MessageInput } from "./coordinator-chat/Composer";
import { acceptedTurn, chatRequest } from "./coordinator-chat/chatRequest";
import { isClear, localCommand, openChatSearch, openChatSettings } from "./coordinator-chat/commands";
import { fetchWindow, mergeWindow } from "./coordinator-chat/delta";
import { rejectionReason } from "./coordinator-chat/draft";
import { EngineSelector } from "./coordinator-chat/Engine";
import { HistoryRow } from "./coordinator-chat/HistoryRow";
import { fallbackStatus, prepend, resumeAction, rows } from "./coordinator-chat/history";
import { latestMessages } from "./coordinator-chat/JumpToLatest";
import { createMemory, MemoryDialog } from "./coordinator-chat/Memory";
import { ownerQuestions } from "./coordinator-chat/OwnerQuestion";
import { PasteWarning, pasteWarning } from "./coordinator-chat/PasteWarning";
import { PolicyPanel } from "./coordinator-chat/Policy";
import { blockFileNavigation } from "./coordinator-chat/pathDrop";
import { RunningWorkers } from "./coordinator-chat/RunningWorkers";
import { recalledDraft } from "./coordinator-chat/recall";
import { historySearch } from "./coordinator-chat/Search";
import { WakeSettings } from "./coordinator-chat/Wake";
import { Welcome } from "./coordinator-chat/Welcome";
import { needsSetup, WorkerPermission } from "./coordinator-chat/WorkerPermission";
import type { WorkerSession } from "./WorkerPanel";

export { chatRequest };
export interface CoordinatorChatProps {
  session?: WorkerSession;
  controls?: Controls;
  focused?: number;
  toggleTasks?: () => void;
  spaceId: string;
  activationEpoch: number;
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
  const scope = untrack(() => ({ spaceId: props.spaceId, activationEpoch: props.activationEpoch }));
  const remote = isRemoteWorkspace();
  const connection = state.useStateStreamToken();
  const topic = keyedTopic(
    () => scope.spaceId,
    (id) => state.useTopic(`chat:${id}`) as { value?: ChatChanged },
  );
  const request = (action: ChatAction) => chatRequest(scope, action);
  const [access, setAccess] = createSignal<ChatAccess_Serialize>();
  const [snapshot, setSnapshot] = createSignal<Snapshot>();
  const [wake, setWake] = createSignal<WakeStatus_Serialize>();
  const [manager, setManager] = createSignal(false);
  const [history, setHistory] = createSignal<ChatPage_Serialize>({ records: [], nextBefore: null });
  const entries = createMemo(() => rows(history().records));
  const [setup, setSetup] = createSignal(false);
  const [ready, setReady] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const [paging, setPaging] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const { media, recall, draft, edit: setDraft, submitted, rejected, accepted } = recalledDraft(scope, remote);
  onCleanup(media.mount());
  const { retry, setRetry } = media;
  const [hold, setHold] = createSignal(false);
  const [working, setBusy] = createSignal(false);
  const busy = () => working() || media.sending();
  // Scope this capability to the sending page, never to persisted history.
  const sent = new Set<string>();
  let pending = false, disposed = false;
  let fetching = false, again = false;
  let serial = 0;
  let cursor: string | undefined;
  let log: HTMLDivElement | undefined;
  const search = historySearch(request, () => log);
  let composer: HTMLTextAreaElement | undefined;
  const latest = latestMessages(() => log, search, () => composer);
  const viewed = () => search.page() ?? history();
  const displayed = createMemo(() => search.page() ? rows(viewed().records) : entries());
  onCleanup(() => { disposed = true; serial++; });
  const active = () => !!connection() && ready() && !failed();
  const change = () => topic()?.value;
  const progress = () => latestActivity(snapshot(), change());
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
      const result = await fetchWindow(request, snapshot(), cursor);
      if (id !== serial) return;
      const previous = snapshot();
      const next = result.snapshot;
      if (next.change.activationEpoch !== scope.activationEpoch) throw Error();
      const hint = change();
      const reset = !ready() || previous?.change.generation !== next.change.generation || (cursor && !result.delta);
      if (!reset && next.change.revision < (previous?.change.revision ?? 0)) throw Error();
      if (again && hint?.activationEpoch === scope.activationEpoch && next.change.revision < hint.revision) return;
      cursor = result.cursor ?? undefined;
      latest.received(previous, next);
      setHistory((old) => reset ? next.page : mergeWindow(old, next.page));
      setAccess(result.access ?? undefined);
      setSnapshot(next);
      setWake(result.wake ?? undefined);
      setManager(result.policy_access === true);
      for (const { seq, turn, item } of next.page.records) {
        if (item.kind === "mindMap" && turn && props.session) {
          if (previous && seq > previous.change.revision)
            window.dispatchEvent(new CustomEvent("tyller:mind-map-created", { detail: props.session.props.worktreeRoot }));
          if (sent.delete(turn)) {
            const session = props.session;
            void import("./coordinator-chat/MindMapCard").then(m =>
              m.openCreatedMap(session, item.file, () => !disposed && !!connection() && props.session === session));
          }
        }
        if (turn && item.kind === "turn" && ["completed", "failed", "cancelled", "uncertain"].includes(item.state))
          sent.delete(turn);
      }
      setReady(true);
      setFailed(false);
    } catch {
      if (id === serial && !again) { search.close(); setFailed(true); }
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
    search.close();
    cursor = undefined;
    sent.clear();
    setReady(false);
    if (remote) {
      setSnapshot(undefined);
      setHistory({ records: [], nextBefore: null });
    }
    refresh();
  });
  createEffect(
    () => [change()?.activationEpoch, change()?.revision, change()?.generation],
    ([epoch, revision, generation]) => {
      const current = snapshot()?.change;
      if (epoch === scope.activationEpoch && (revision !== current?.revision || generation !== current?.generation)) refresh();
    },
  );
  // Saving Space permissions changes readiness without adding chat records.
  createEffect(() => [props.session?.catalog?.()?.mcp, props.session?.catalog?.()?.access] as const, ([mcp, mode], old) => {
    if (old && (mcp !== old[0] || mode !== old[1])) refresh();
  });
  // A remote stream can miss the final change. Recheck only a stalled turn,
  // resetting the timer on streamed progress and stopping on disconnect.
  createEffect(
    () => active() && snapshot()?.activeTurn && snapshot()?.change.revision,
    (revision) => {
      if (typeof revision !== "number") return;
      const timer = setInterval(() => { if (!fetching) refresh(); }, 5000);
      return () => clearInterval(timer);
    },
  );
  async function older() {
    const selected = search.page();
    const before = viewed().nextBefore;
    if (before === null || paging() || !active()) return;
    const token = connection();
    setPaging(true);
    setNotice("");
    try {
      const result = await chatRequest(scope, { kind: "page", before });
      if (selected !== search.page() || disposed || token !== connection() || !active()) return;
      if (result.kind !== "page") throw Error();
      const height = log?.scrollHeight ?? 0;
      if (selected) search.select(prepend(selected, result.page, before));
      else setHistory((old) => prepend(old, result.page, before));
      queueMicrotask(() => {
        if (log) log.scrollTop += log.scrollHeight - height;
        latest.measure();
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
      setNotice(`Saved a private copy in ${result.path}`);
    } catch {
      setNotice("Could not archive this chat.");
    } finally {
      pending = false;
      setBusy(false);
    }
  }
  const writable = () => snapshot() && !snapshot()?.readOnly;
  const space = () => props.session?.props.name || "this Space";
  const canApprove = () => !!(manager() && writable() && snapshot()?.canAssign && access()?.rights.approve !== false);
  const canSend = () => writable() && snapshot()?.canAssign === true && snapshot()?.available &&
    (access()?.ready ?? true) && (access()?.rights.send ?? true);
  const canStop = () => writable() && (access()?.rights.stop ?? true) && snapshot()?.canStop === true && snapshot()?.activeTurn;
  const warning = createMemo(() => pasteWarning(draft()));
  const stale = () => retry() && retry()?.generation !== snapshot()?.change.generation;
  const attached = () => media.items().length > 0;
  const intakeFiles = intake(media, remote, () => snapshot()?.change.generation ?? 0, () => !!(active() && canSend() && !busy() && !retry() && !disposed));
  const enabled = (text = draft()) =>
    active() && !busy() && canSend() &&
    (isClear(text)
      ? !attached()
      : !hold() && (!access()?.pending || access()?.pending?.agentId === access()?.active.agentId)) &&
    !stale() &&
    (!!text.trim() || attached()) &&
    (!attached() || (access()?.choiceRevision != null) &&
      (snapshot()?.imageSupport === "supported" || snapshot()?.imageSupport === "unknown") && media.items().every(i => i.id)) &&
    !localCommand(text) && !(text === draft() ? warning() : pasteWarning(text));
  async function mutate(stop: boolean, text = draft()) {
    const current = snapshot();
    if (pending || !current || !active()) return;
    const generation = current.change.generation;
    let action: Send | Extract<ChatAction, { kind: "stop" }>;
    if (stop) {
      if (!canStop() || !current.activeTurn) return;
      action = { kind: "stop", turn: current.activeTurn, generation };
    } else {
      if (!enabled(text)) return;
      search.close();
      action = retry() ?? {
        kind: "sendMessage",
        choiceRevision: access()?.choiceRevision ?? undefined,
        request: newRequestId(),
        ...(attached() ? {images: media.items().map(i=>i.id ?? "")} : {}),
        text,
        generation,
      };
    }
    pending = true;
    setBusy(true);
    setNotice("");
    try {
      if (action.kind === "sendMessage") { media.setSending(true); submitted(); latest.sent(); }
      const result = await request(action);
      if (action.kind === "sendMessage") {
        const turn = acceptedTurn(action, result);
        if (turn) sent.add(turn);
        accepted(isClear(action.text) ? { text: "" } : action);
        media.clear();
      } else if (result.kind !== "changed") throw Error();
    } catch (error) {
      if (action.kind === "sendMessage") {
        const reason = !retry() && (rejectionReason(error) ?? (isClear(action.text) && "Couldn’t start a new conversation."));
        if (reason) {
          rejected(action.text);
          setNotice(reason);
        } else setRetry(action);
      } else setNotice("Stop was not confirmed. Check the turn status.");
    } finally {
      media.setSending(false);
      pending = false;
      setBusy(false);
      refresh();
    }
  }
  const memory = createMemory({request, refresh, active, space, records: () => history().records,
    generation: () => snapshot()?.change.generation ?? 0,
    writable: () => !!(active() && writable() && (access()?.rights.manage ?? !remote))});
  const questions = ownerQuestions(scope, () => props.session?.catalog?.()?.tasks ?? [], displayed, () => log, () => !active() || !writable() || !snapshot()?.canAssign);
  let searchTrigger!: HTMLSpanElement, picker: HTMLButtonElement | undefined;
  const phone = () => window.matchMedia?.("(max-width: 639px)")?.matches;
  createEffect(() => (canSend() && snapshot()?.available && (props.focused ?? 1)), (focus) => {
    if (focus) queueMicrotask(() => composer?.focus({ preventScroll: true }));
  });
  return (
    <section onDragOver={blockFileNavigation} onDrop={blockFileNavigation} aria-label="Space chat" class="flex h-full min-h-0 min-w-0 flex-col gap-2 overflow-y-auto bg-koma-bg p-3 pb-[max(.75rem,env(safe-area-inset-bottom))] text-xs text-koma-fg">
      <header class="flex shrink-0 items-center gap-2 border-b border-koma-border pb-2">
        <strong class="mr-auto min-w-0 flex-1 truncate">{props.session?.props.name || "Coordinator"}</strong>
        <questions.Jump />
        <Show when={active()}><span class="contents" ref={searchTrigger}><search.Toggle /></span></Show>
        <Show when={props.toggleTasks}>
          <Button variant="ghost" size="sm" onClick={() => props.toggleTasks?.()}>Tasks</Button>
        </Show>
        <Show when={(props.focused ?? 1) > 0 && (snapshot() || props.controls)}>
          <ChatSettings
            active={active()}
            controls={props.controls}
            memory={() => memory.open("index")}
            setup={active() && canSend() && needsSetup(access()) ? () => setSetup(true) : undefined}
            advanced={() => (
              <>
                <Show when={!active() || !(snapshot()?.available || wake()?.enabled)}>
                  <p>Connect an available agent to manage advanced settings.</p>
                </Show>
                <Show when={active() && (snapshot()?.available || wake()?.enabled) && wake()}>
                  {(status) => (
                    <WakeSettings
                      status={status()}
                      generation={snapshot()?.change.generation ?? 0}
                      disabled={!writable() || busy()}
                      canAssign={!!canSend() && !!snapshot()?.available}
                      tasks={props.session?.catalog()?.tasks}
                      request={request}
                      refresh={refresh}
                    />
                  )}
                </Show>
                <Show when={active() && manager() && writable() && snapshot()?.available && snapshot()}>
                  {(current) => (
                    <PolicyPanel mode="settings"
                      snapshot={current()}
                      request={request}
                    />
                  )}
                </Show>
              </>
            )}
          />
        </Show>
      </header>
      <search.Panel />
      <Announcement snapshot={ready() ? snapshot() : undefined} />
      <MemoryDialog memory={memory} />
      <Show when={props.session?.error?.()}>{(error) => <p role="alert">{errorText(error())}</p>}</Show>
      <Show when={!active()}>
        <div aria-live="polite">
          {!connection()
            ? "Disconnected. Waiting to reconnect…"
            : failed()
              ? "Chat unavailable."
              : "Loading chat…"}
        </div>
        <Show when={failed() && connection()}>
          <Button variant="outline" onClick={refresh}>Retry</Button>
        </Show>
      </Show>
      <Show when={snapshot()}>
        {(current) => (
          <>
            <Show when={current().available && current().cliOnly}>
              <p role="status">
                CLI restrictions only. The host sandbox is unavailable. Shell, file edits and
                approval prompts are disabled. {access()?.rights.terminalMcp ? "Only Tyller tools are connected." : "Worker tools are off."}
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
            <div class="relative mx-auto min-h-0 min-w-0 w-full max-w-3xl flex-1">
              <div ref={log} role="log" aria-label="Chat history" aria-live="off"
                class="h-full select-text overflow-y-auto [overflow-anchor:none]">
                <div class={displayed().length ? "flow-root" : "h-full"}>
                  <Show when={viewed().nextBefore !== null}>
                    <Button
                      variant="ghost"
                      disabled={paging() || !active()}
                      onClick={() => void older()}
                    >
                      Load earlier messages
                    </Button>
                  </Show>
                  <For
                    each={displayed()}
                    keyed={(r) => r.seq}
                    fallback={
                      <Welcome ready={!!canSend()} examples={!draft() && !busy() && !retry()}
                        fill={(text) => { setDraft(text); composer?.focus(); }} />
                    }
                  >
                    {(row) => <Show when={!row().ask} fallback={<questions.At row={row()} />}><HistoryRow canApprove={canApprove()} scope={scope} visible={(props.focused ?? 1) > 0} memory={memory} agents={access()?.agents} row={row()} session={props.session}
                      liveContext={current().activeTurn === row().record.turn ? progress()?.context : undefined}
                      activity={current().activeTurn === row().record.turn ? progress()?.activity : undefined}
                      activityAt={current().activeTurn === row().record.turn ? progress()?.activityAt : undefined}
                      review={wake()?.follow?.pending.find(r=>String(r.task)===row().worker?.task)}
                      resume={canSend() && !current().activeTurn ? (r) => void request(resumeAction(r, current().change.generation))
                        .catch(() => setNotice("Could not continue. Check the task and try again.")).finally(refresh) : undefined}
                      compose={canSend() ? () => composer?.focus() : undefined}
                      switchAgent={access()?.rights.manage && access()?.rights.send && writable() ? () => picker?.click() : undefined} /></Show>}
                  </For>
                  <questions.Earlier />
                  <Show when={!search.page() && fallbackStatus(current(), history())}>
                    {(status) => <p role="status" aria-live="off">{status()}</p>}
                  </Show>
                </div>
              </div>
              <latest.Jump />
            </div>
            <div class="mx-auto max-h-[42%] w-full max-w-3xl shrink-0 overflow-y-auto empty:hidden">
              <Show when={props.session?.key}>
                {(key) => <DecisionSlot follow={wake()?.follow?.enabled} agents={access()?.agents} sessionKey={key()} visible={(props.focused ?? 1) > 0} />}
              </Show>
              <Show when={active() && current().state === "awaitingApproval"}>
                <Show when={canApprove()} fallback={<p class="text-koma-dim">The Space owner needs to approve this action.</p>}>
                  <PolicyPanel mode="decisions" snapshot={current()} refresh={refresh} canApprove request={request} />
                </Show>
              </Show>
              <Show when={active() && canSend() && !current().activeTurn && access()}>
                {(value) => <WorkerPermission follow={wake()?.follow?.enabled} session={props.session} access={value()} spaceId={scope.spaceId}
                  epoch={scope.activationEpoch} refresh={refresh} opened={setup()} close={() => setSetup(false)}
                  latest={entries().filter(row => row.user !== undefined).at(-1)}
                  canRetry={!attached() && !draft() && !busy() && !retry() && !hold() && !value().pending}
                  retry={text => { setDraft(text); void mutate(false, text); }} />}
              </Show>
            </div>
            <Show when={notice()}>
              <p role="alert" class="mx-auto w-full max-w-3xl">{notice()}</p>
            </Show>
            <Show when={canSend()}>
              <PasteWarning issue={warning()} />
              <Show when={retry()}>
                <DeliveryNotice stale={stale()} disabled={busy()} discard={() => { media.clear(); setDraft(""); }} />
              </Show>
            </Show>
            <RunningWorkers session={props.session} />
            <section aria-label="Message composer" onDrop={intakeFiles.drop} class="mx-auto grid w-full max-w-3xl shrink-0 grid-cols-[minmax(0,max-content)_minmax(0,1fr)_auto] max-sm:grid-cols-[fit-content(36%)_minmax(0,1fr)_auto] coordinator-composer relative items-center gap-1 rounded-xl border border-koma-border bg-koma-active p-1 shadow-md focus-within:border-koma-accent focus-within:ring-2 focus-within:ring-koma-accent/25">
              <Show when={canSend()}>
                <ImageStrip draft={media} support={current().imageSupport} disabled={busy() || !!retry()} generation={current().change.generation} />
                <MessageInput intake={intakeFiles} inputRef={el => { composer = el; }}
                  connected={active()} draft={draft()} edit={setDraft} phone={phone}
                  context={{ recall, clear: attached() ? undefined : () => void mutate(false, "/clear"),
                    manage: !!access()?.rights.manage, place: props.session?.props.rules,
                    tasks: props.toggleTasks, model: () => picker?.click(), search: () => openChatSearch(searchTrigger),
                    settings: () => openChatSettings(searchTrigger) }}
                  readonly={busy() || !!retry()}
                  submit={() => { if (!retry()) void mutate(false); }}
                />
              </Show>
              <Show when={active() && snapshot()}>
                {(current) => (
                  <EngineSelector
                    liveContext={progress()?.context}
                    fullAccess={props.session?.catalog?.()?.access !== "limited"}
                    access={access()}
                    onHold={setHold}
                    notReady={!canSend()}
                    triggerRef={button => { picker = button; }}
                    snapshot={current()}
                    disabled={busy()}
                    request={request}
                    refresh={refresh}
                  />
                )}
              </Show>
              <div class="order-last col-start-3 ml-auto flex items-center gap-1">
                <QueueHint busy={busy()} queue={!!(canSend() && !retry() && !hold() && (busy() || current().activeTurn))}
                  last={canStop() && current().state === "running" ? progress()?.activityAt : undefined} />
                <Show when={canStop()}>
                  <MessageButton stop label="Stop reply" disabled={!active() || busy()} run={() => void mutate(true)} />
                </Show>
                <Show when={canSend()}><ImageFilePicker disabled={!active() || busy() || !!retry()} add={intakeFiles.add} /></Show>
                <Show when={canSend() && (attached() || draft().trim() || !current().activeTurn)}>
                  <MessageButton disabled={!enabled()} run={() => void mutate(false)}
                    label={retry() ? "Retry message" : current().activeTurn ? "Queue message" : "Send"} />
                </Show>
              </div>
            </section>
          </>
        )}
      </Show>
    </section>
  );
}
