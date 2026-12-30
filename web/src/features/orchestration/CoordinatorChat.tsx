import type { ChatAction } from "@/core/bindings";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { ImageFilePicker } from "@/ui/image-file-picker";
import { createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import { DecisionSlot } from "./ApprovalBar";
import { errorText } from "./approveGroup";
import { QueueHint } from "./coordinator-chat/Activity";
import { Announcement } from "./coordinator-chat/Announcement";
import { intake } from "./coordinator-chat/attachments/intake";
import { ImageStrip } from "./coordinator-chat/attachments/Photo";
import { ChatAdvanced } from "./coordinator-chat/ChatAdvanced";
import { ChatSettings, type Controls } from "./coordinator-chat/ChatSettings";
import { ChatSwitcher } from "./coordinator-chat/ChatSwitcher";
import { DeliveryNotice, MessageButton, MessageInput } from "./coordinator-chat/Composer";
import { ConnectionStatus } from "./coordinator-chat/ConnectionStatus";
import { chatSelection } from "./coordinator-chat/chatNavigation";
import { acceptedTurn, chatRequest } from "./coordinator-chat/chatRequest";
import { isClear, localCommand, openChatSearch, openChatSettings } from "./coordinator-chat/commands";
import { draftContext, rejectionReason } from "./coordinator-chat/draft";
import { EngineSelector } from "./coordinator-chat/Engine";
import { ChatTitle, FollowUps } from "./coordinator-chat/FollowUps";
import { HistoryRow } from "./coordinator-chat/HistoryRow";
import { fallbackStatus } from "./coordinator-chat/history";
import { createMemory, MemoryDialog } from "./coordinator-chat/Memory";
import { type NextStepActions, newestReply } from "./coordinator-chat/NextStep";
import { ownerQuestions } from "./coordinator-chat/OwnerQuestion";
import { PasteWarning, pasteWarning } from "./coordinator-chat/PasteWarning";
import { PolicyPanel } from "./coordinator-chat/Policy";
import { blockFileNavigation } from "./coordinator-chat/pathDrop";
import { answerReplies } from "./coordinator-chat/Reply";
import { recalledDraft } from "./coordinator-chat/recall";
import { StorageWarning } from "./coordinator-chat/StorageWarning";
import { useChatWindow } from "./coordinator-chat/useChatWindow";
import { Welcome } from "./coordinator-chat/Welcome";
import { needsSetup, WorkerPermission } from "./coordinator-chat/WorkerPermission";
import { maySend } from "./taskReviews";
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
type Send = Extract<ChatAction, { kind: "sendMessage" }>;
export function CoordinatorChat(props: CoordinatorChatProps) {
  const key = draftContext(props);
  return (
    <Show keyed when={key()}>
      {(_key: string) => <ChatSelection {...props} />}
    </Show>
  );
}
function ChatSelection(props: CoordinatorChatProps) {
  const { id, select, error } = chatSelection(props);
  return (
    <>
      <Show when={error()}><p role="alert">{error()}</p></Show>
      <Show keyed when={id() ?? "initial"}>
        {(key: string) => (
          <Conversation
            {...props}
            select={select}
            chatId={key === "initial" ? undefined : key}
          />
        )}
      </Show>
    </>
  );
}

function Conversation(props: CoordinatorChatProps & {
  chatId?: string;
  select: (id: string, automatic?: boolean) => void;
}) {
  const scope = untrack(() => ({
    spaceId: props.spaceId,
    activationEpoch: props.activationEpoch,
    chatId: props.chatId,
  }));
  const remote = isRemoteWorkspace();
  const [setup, setSetup] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const { media, recall, draft, edit: setDraft, submitted, rejected, accepted, discard } = recalledDraft(scope, remote);
  onCleanup(media.mount());
  const { reviewing: retry, setRetry } = media;
  const [hold, setHold] = createSignal(false);
  const [working, setBusy] = createSignal(false);
  const busy = () => working() || media.sending();
  let pending = false;
  const {request,connection,access,snapshot,history,entries,wake,manager,ready,failed,active,disposed,
    chatTasks,belongs,maps,progress,refresh,older,search,latest,displayed,paging,viewed,composer,setComposer,log,setLog} =
      useChatWindow(props,scope,remote,media,setNotice);
  const replies = answerReplies(scope, remote, { log, rows: displayed, search, notify: setNotice,
    locked: () => busy() || retry(), focus: () => composer()?.focus() });
  const generation = () => snapshot()?.change.generation;
  const writable = () => snapshot() && !snapshot()?.readOnly;
  const space = () => props.session?.props.name || "this Space";
  const canApprove = () => !!(manager() && writable() && snapshot()?.canAssign && access()?.rights.approve !== false);
  const canSend = () => maySend(snapshot(), access());
  const canStop = () => writable() && (access()?.rights.stop ?? true) && snapshot()?.canStop === true && snapshot()?.activeTurn;
  const warning = createMemo(() => pasteWarning(replies.message(draft()).text));
  const stale = () => media.stale(generation(), access()?.choiceRevision);
  const attached = () => media.items().length > 0;
  const intakeFiles = intake(media, remote, () => generation() ?? 0, () => !!(active() && canSend() && !busy() && !retry() && !disposed()));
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
  const answered = createMemo(() => entries().filter((row) => row.answer && !row.worker).at(-1));
  const newest = createMemo(() => newestReply(entries()));
  const next: NextStepActions = {
    request, refresh, generation, choice: () => access()?.choiceRevision ?? undefined,
    tasks: () => props.session?.catalog?.()?.tasks, focus: () => composer()?.focus(),
    edit: (text) => { setDraft(draft().trim() ? `${draft()}\n\n${text}` : text); composer()?.focus(); },
  };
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
      action = media.retry() ?? {
        kind: "sendMessage",
        choiceRevision: access()?.choiceRevision ?? undefined,
        ...replies.message(text),
        ...(attached() ? {images: media.items().map(i=>i.id ?? "")} : {}),
        generation,
      };
    }
    pending = true;
    setBusy(true);
    setNotice("");
    try {
      if (action.kind === "sendMessage") { submitted(action); latest.sent(); }
      const result = await request(action);
      if (action.kind === "sendMessage") {
        const turn = acceptedTurn(action, result);
        if (turn) maps.sent(turn);
        accepted(isClear(action.text) ? { text: "" } : { ...action, text: replies.settle(action, true) });
      } else if (result.kind !== "changed") throw Error();
    } catch (error) {
      if (action.kind === "sendMessage") {
        const reason = !retry() && (rejectionReason(error) ?? (isClear(action.text) && "Couldn’t start a new conversation."));
        if (reason) {
          rejected(replies.settle(action, false));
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
    generation: () => generation() ?? 0,
    writable: () => !!(active() && writable() && (access()?.rights.manage ?? !remote))});
  const questionScope = {
    ...scope,
    get generation() { return generation(); },
    get chatId() { return snapshot()?.chats?.current ?? scope.chatId; },
  };
  const questions = ownerQuestions(questionScope, () => props.session, displayed, log,
    () => !active() || !writable() || !snapshot()?.canAssign, belongs);
  let searchTrigger!: HTMLSpanElement, picker: HTMLButtonElement | undefined;
  const around = () => ({
    session: props.session,
    wake: wake(),
    canAct: active() && canSend(),
    canCheck: !!(active() && writable() && snapshot()?.canAssign),
    request,
    refresh,
    ready: snapshot(),
  });
  const phone = () => window.matchMedia?.("(max-width: 639px)")?.matches;
  createEffect(createMemo(() => canSend() && snapshot()?.available && (props.focused ?? 1)), (focus) => {
    if (focus) queueMicrotask(() => composer()?.focus({ preventScroll: true }));
  });
  return (
    <section onDragOver={blockFileNavigation} onDrop={blockFileNavigation} aria-label="Space chat" class="flex h-full min-h-0 min-w-0 flex-col gap-2 overflow-y-auto bg-koma-bg p-3 pb-[max(.75rem,env(safe-area-inset-bottom))] text-xs text-koma-fg">
      <header class="flex flex-wrap shrink-0 items-center gap-x-2 gap-y-0! border-b border-koma-border pb-2">
        <ChatTitle {...around()} />
        <Show when={active() && snapshot()?.chats}>
          {chats => <ChatSwitcher chats={chats()} manage={!!access()?.rights.manage && !!writable()}
            request={request} refresh={refresh} select={props.select} />}
        </Show>
        <questions.Jump />
        <Show when={active()}><span class="contents" ref={searchTrigger}><search.Toggle /></span></Show>
        <Show when={props.toggleTasks}>
          <Button variant="ghost" size="sm" onClick={() => props.toggleTasks?.()}>Tasks</Button>
        </Show>
        <Show when={(props.focused ?? 1) > 0 && (snapshot() || props.controls)}>
          <ChatSettings
            active={active()}
            controls={props.controls}
            look={{ ...next, wake: wake(), openTasks: props.toggleTasks }}
            memory={() => memory.open("index")}
            setup={active() && canSend() && needsSetup(access()) ? () => setSetup(true) : undefined}
            advanced={() => <ChatAdvanced snapshot={snapshot()} wake={wake()} active={active()} manager={manager()} busy={busy()}
              canSend={canSend()} tasks={chatTasks()} request={request} refresh={refresh} />}
          />
        </Show>
      </header>
      <search.Panel />
      <Announcement snapshot={ready() ? snapshot() : undefined} />
      <MemoryDialog memory={memory} />
      <Show when={props.session?.error?.()}>{(error) => <p role="alert">{errorText(error())}</p>}</Show>
      <Show when={!active()}>
        <ConnectionStatus connected={!!connection()} failed={failed()} retry={refresh} />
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
            <Show when={current().chats?.items.find(item => item.id === current().chats?.current)?.target}>
              {(target) => (
                <div class="flex flex-wrap items-center gap-2">
                  <p role="status">Archived</p>
                  <Button variant="ghost" class="max-sm:min-h-11" onClick={() => props.select(target())}>
                    Open continuing chat
                  </Button>
                  <Show when={draft()}>
                    <Disclosure class="w-full" summaryClass="min-h-11" summary="Unsent draft · select text to copy">
                      <p class="whitespace-pre-wrap break-words select-text">{draft()}</p>
                    </Disclosure>
                  </Show>
                </div>
              )}
            </Show>
            <Show when={current().storageWarning}>
              <StorageWarning local={!remote} disabled={busy() || !active()} request={request} notify={setNotice} />
            </Show>
            <div class="relative mx-auto min-h-0 min-w-0 w-full max-w-3xl flex-1">
              <div ref={setLog} role="log" aria-label="Chat history" aria-live="off"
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
                        fill={(text) => { setDraft(text); composer()?.focus(); }} />
                    }
                  >
                    {(row) => <Show when={!row().ask} fallback={<questions.At row={row()} />}><HistoryRow canApprove={canApprove()} scope={scope} visible={(props.focused ?? 1) > 0} memory={memory} agents={access()?.agents} row={row()} session={props.session}
                      liveContext={current().activeTurn === row().record.turn ? progress()?.context : undefined}
                      activity={current().activeTurn === row().record.turn ? progress()?.activity : undefined}
                      activityAt={current().activeTurn === row().record.turn ? progress()?.activityAt : undefined}
                      review={wake()?.follow?.pending.find(r=>String(r.task)===row().worker?.task)}
                      resume={canSend() && !current().activeTurn ? (turn) => void request({ kind: "continueReply", turn, generation: current().change.generation })
                        .catch(() => setNotice("Could not continue. Check the task and try again.")).finally(refresh) : undefined}
                      next={row() === newest() && !current().activeTurn && !retry() && enabled("next") ? next : undefined}
                      newest={row() === answered()} reply={canSend() && !retry() ? () => replies.start(row()) : undefined} reveal={replies.reveal}
                      compose={canSend() ? () => composer()?.focus() : undefined}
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
                <DeliveryNotice stale={stale()} disabled={busy()} discard={discard} />
              </Show>
            </Show>
            <FollowUps {...around()} />
            <section aria-label="Message composer" onDrop={intakeFiles.drop} class="mx-auto grid w-full max-w-3xl shrink-0 grid-cols-[minmax(0,max-content)_minmax(0,1fr)_auto] max-sm:grid-cols-[fit-content(36%)_minmax(0,1fr)_auto] coordinator-composer relative items-center gap-1 rounded-xl border border-koma-border bg-koma-active p-1 shadow-md focus-within:border-koma-accent focus-within:ring-2 focus-within:ring-koma-accent/25">
              <Show when={canSend()}>
                <replies.Strip />
                <ImageStrip draft={media} support={current().imageSupport} disabled={busy() || retry()} generation={generation() ?? 0} />
                <MessageInput intake={intakeFiles} inputRef={setComposer}
                  connected={active()} draft={draft()} edit={setDraft} phone={phone}
                  context={{ recall: (key) => recall(key) || (key === "Escape" && replies.cancel()), clear: attached() ? undefined : () => void mutate(false, "/clear"),
                    manage: !!access()?.rights.manage, place: props.session?.props.rules,
                    tasks: props.toggleTasks, model: () => picker?.click(), search: () => openChatSearch(searchTrigger),
                    settings: () => openChatSettings(searchTrigger) }}
                  readonly={busy() || retry()}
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
                <Show when={canSend()}><ImageFilePicker disabled={!active() || busy() || retry()} add={intakeFiles.add} /></Show>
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
