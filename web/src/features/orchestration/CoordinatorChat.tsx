import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { ImageFilePicker } from "@/ui/image-file-picker";
import { Show } from "solid-js";
import { DecisionSlot } from "./ApprovalBar";
import { errorText } from "./approveGroup";
import { QueueHint } from "./coordinator-chat/Activity";
import { Announcement } from "./coordinator-chat/Announcement";
import { ImageStrip } from "./coordinator-chat/attachments/Photo";
import { ChatAdvanced } from "./coordinator-chat/ChatAdvanced";
import { ChatSettings, type Controls } from "./coordinator-chat/ChatSettings";
import { ChatSwitcher } from "./coordinator-chat/ChatSwitcher";
import {
  DeliveryNotice,
  MessageButton,
  MessageInput,
} from "./coordinator-chat/Composer";
import { ConnectionStatus } from "./coordinator-chat/ConnectionStatus";
import { ContextRing, contextReading } from "./coordinator-chat/ContextUsage";
import { ConversationLog } from "./coordinator-chat/ConversationLog";
import { chatSelection } from "./coordinator-chat/chatNavigation";
import { chatRequest } from "./coordinator-chat/chatRequest";
import { openChatSearch, openChatSettings } from "./coordinator-chat/commands";
import { draftContext } from "./coordinator-chat/draft";
import { EngineSelector } from "./coordinator-chat/Engine";
import { ChatTitle, FollowUps } from "./coordinator-chat/FollowUps";
import { MemoryDialog } from "./coordinator-chat/Memory";
import { PasteWarning } from "./coordinator-chat/PasteWarning";
import { PolicyPanel } from "./coordinator-chat/Policy";
import { blockFileNavigation } from "./coordinator-chat/pathDrop";
import { StorageWarning } from "./coordinator-chat/StorageWarning";
import { useConversation } from "./coordinator-chat/useConversation";
import {
  needsSetup,
  WorkerPermission,
} from "./coordinator-chat/WorkerPermission";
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
export function CoordinatorChat(props: CoordinatorChatProps) {
  const key = draftContext(props);
  return (
    <Show keyed when={key()}>
      {(_key: string) => <ChatSelection {...props} />}
    </Show>
  );
}
function ChatSelection(props: CoordinatorChatProps) {
  const { id, select, error, locating } = chatSelection(props);
  return (
    <>
      <Show when={error()}>
        <p role="alert">
          {error()}{" "}
          <Button
            size="sm"
            variant="outline"
            onClick={() => select(id() ?? "base")}
          >
            Stay here
          </Button>
        </p>
      </Show>
      <Show keyed when={id() ?? "initial"}>
        {(key: string) => (
          <Conversation
            {...props}
            select={select}
            locating={locating()}
            chatId={key === "initial" ? undefined : key}
          />
        )}
      </Show>
    </>
  );
}

function Conversation(
  props: CoordinatorChatProps & {
    chatId?: string;
    locating?: boolean;
    select: (id: string, automatic?: boolean) => void;
  },
) {
  const state = useConversation(props);
  const sendLabel = () => {
    if (state.retry()) return "Retry message";
    return state.view.snapshot()?.activeTurn ? "Queue message" : "Send";
  };
  const {
    scope,
    remote,
    setup,
    setSetup,
    notice,
    setNotice,
    saved,
    retry,
    hold,
    setHold,
    busy,
    view,
    replies,
    generation,
    writable,
    canApprove,
    canSend,
    canStop,
    warning,
    stale,
    attached,
    intakeFiles,
    enabled,
    next,
    mutate,
    memory,
    questions,
    around,
    phone,
  } = state;
  const { media, recall, draft, edit: setDraft, discard } = saved;
  const {
    request,
    connection,
    access,
    snapshot,
    entries,
    wake,
    manager,
    ready,
    failed,
    active,
    chatTasks,
    progress,
    refresh,
    search,
    setComposer,
  } = view;
  const reading = contextReading(view);
  const meter = () => <ContextRing reading={reading()} />;
  let searchTrigger!: HTMLSpanElement, picker: HTMLButtonElement | undefined;
  return (
    <section
      onDragOver={blockFileNavigation}
      onDrop={blockFileNavigation}
      aria-label="Space chat"
      class="space-chat flex flex-col gap-2 md:gap-2! bg-koma-bg text-xs text-koma-fg"
    >
      <header class="chat-header shrink-0 border-b border-koma-border pb-2">
        <ChatTitle {...around()} />
        <div class="chat-actions">
          <Show when={active() && snapshot()?.chats}>
            {(chats) => (
              <ChatSwitcher
                chats={chats()}
                manage={!!access()?.rights.manage && !!writable()}
                request={request}
                refresh={refresh}
                select={props.select}
              />
            )}
          </Show>
          <questions.Jump />
          <Show when={active()}>
            <span class="contents" ref={searchTrigger}>
              <search.Toggle />
            </span>
          </Show>
          <Show when={props.toggleTasks}>
            <Button
              variant="ghost"
              size="sm"
              onClick={() => props.toggleTasks?.()}
            >
              Tasks
            </Button>
          </Show>
          <Show when={(props.focused ?? 1) > 0 && (snapshot() || props.controls)}>
            <ChatSettings
              active={active()}
              controls={props.controls}
              look={{ ...next, wake: wake(), openTasks: props.toggleTasks }}
              memory={() => memory.open("index")}
              setup={
                active() && canSend() && needsSetup(access())
                  ? () => setSetup(true)
                  : undefined
              }
              advanced={() => (
                <ChatAdvanced
                  snapshot={snapshot()}
                  wake={wake()}
                  active={active()}
                  manager={manager()}
                  busy={busy()}
                  canSend={canSend()}
                  tasks={chatTasks()}
                  request={request}
                  refresh={refresh}
                />
              )}
            />
          </Show>
        </div>
      </header>
      <search.Panel />
      <Announcement snapshot={ready() ? snapshot() : undefined} />
      <MemoryDialog memory={memory} />
      <Show when={props.session?.error?.()}>
        {(error) => <p role="alert">{errorText(error())}</p>}
      </Show>
      <Show when={!active()}>
        <ConnectionStatus
          connected={!!connection()}
          failed={failed()}
          retry={refresh}
        />
      </Show>
      <Show when={snapshot()}>
        {(current) => (
          <>
            <Show when={current().available && current().cliOnly}>
              <p role="status">
                CLI restrictions only. The host sandbox is unavailable. Shell,
                file edits and approval prompts are disabled.{" "}
                {access()?.rights.terminalMcp
                  ? "Only Tyller tools are connected."
                  : "Worker tools are off."}
              </p>
            </Show>
            <Show
              when={
                current().chats?.items.find(
                  (item) => item.id === current().chats?.current,
                )?.target
              }
            >
              {(target) => (
                <div class="flex flex-wrap items-center gap-2">
                  <p role="status">Archived</p>
                  <Button
                    variant="ghost"
                    class="max-sm:min-h-11"
                    onClick={() => props.select(target())}
                  >
                    Open continuing chat
                  </Button>
                  <Show when={draft()}>
                    <Disclosure
                      class="w-full"
                      summaryClass="min-h-11"
                      summary="Unsent draft · select text to copy"
                    >
                      <p class="whitespace-pre-wrap break-words select-text">
                        {draft()}
                      </p>
                    </Disclosure>
                  </Show>
                </div>
              )}
            </Show>
            <Show when={current().storageWarning}>
              <StorageWarning
                local={!remote}
                disabled={busy() || !active()}
                request={request}
                notify={setNotice}
              />
            </Show>
            <ConversationLog
              {...props}
              state={state}
              current={current()}
              openPicker={() => picker?.click()}
            />
            <div class="chat-decisions empty:hidden">
              <Show when={props.session?.key}>
                {(key) => (
                  <DecisionSlot
                    follow={wake()?.follow?.enabled}
                    agents={access()?.agents}
                    sessionKey={key()}
                    visible={(props.focused ?? 1) > 0}
                  />
                )}
              </Show>
              <Show when={active() && current().state === "awaitingApproval"}>
                <Show
                  when={canApprove()}
                  fallback={
                    <p class="text-koma-dim">
                      The Space owner needs to approve this action.
                    </p>
                  }
                >
                  <PolicyPanel
                    mode="decisions"
                    snapshot={current()}
                    refresh={refresh}
                    canApprove
                    request={request}
                  />
                </Show>
              </Show>
              <Show
                when={
                  active() && canSend() && !current().activeTurn && access()
                }
              >
                {(value) => (
                  <WorkerPermission
                    follow={wake()?.follow?.enabled}
                    session={props.session}
                    access={value()}
                    spaceId={scope.spaceId}
                    epoch={scope.activationEpoch}
                    refresh={refresh}
                    opened={setup()}
                    close={() => setSetup(false)}
                    latest={entries()
                      .filter((row) => row.user !== undefined)
                      .at(-1)}
                    canRetry={
                      !attached() &&
                      !draft() &&
                      !busy() &&
                      !retry() &&
                      !hold() &&
                      !value().pending
                    }
                    retry={(text) => {
                      setDraft(text);
                      void mutate(false, text);
                    }}
                  />
                )}
              </Show>
            </div>
            <Show when={notice()}>
              <p role="alert" class="mx-auto w-full max-w-3xl">
                {notice()}
              </p>
            </Show>
            <Show when={canSend()}>
              <PasteWarning issue={warning()} />
              <Show when={retry()}>
                <DeliveryNotice
                  stale={stale()}
                  disabled={busy()}
                  discard={discard}
                />
              </Show>
            </Show>
            <FollowUps {...around()} />
            <section
              aria-label="Message composer"
              onDrop={intakeFiles.drop}
              class="coordinator-composer grid gap-1 rounded-xl border border-koma-border bg-koma-active shadow-md focus-within:border-koma-accent focus-within:ring-2 focus-within:ring-koma-accent/25"
            >
              <Show when={canSend()}>
                <replies.Strip />
                <ImageStrip
                  draft={media}
                  support={current().imageSupport}
                  disabled={busy() || retry()}
                  generation={generation() ?? 0}
                />
                <MessageInput
                  intake={intakeFiles}
                  inputRef={setComposer}
                  connected={active()}
                  draft={draft()}
                  edit={setDraft}
                  phone={phone}
                  context={{
                    recall: (key) =>
                      recall(key) || (key === "Escape" && replies.cancel()),
                    clear: attached()
                      ? undefined
                      : () => void mutate(false, "/clear"),
                    manage: !!access()?.rights.manage,
                    place: props.session?.props.rules,
                    tasks: props.toggleTasks,
                    model: () => picker?.click(),
                    search: () => openChatSearch(searchTrigger),
                    settings: () => openChatSettings(searchTrigger),
                  }}
                  readonly={busy() || retry()}
                  submit={() => {
                    if (!retry()) void mutate(false);
                  }}
                />
              </Show>
              <Show
                when={active() && snapshot()}
                fallback={<div class="agent-choice">{meter()}</div>}
              >
                {(current) => (
                  <EngineSelector
                    meter={meter()}
                    fullAccess={
                      props.session?.catalog?.()?.access !== "limited"
                    }
                    access={access()}
                    onHold={setHold}
                    notReady={!canSend()}
                    triggerRef={(button) => {
                      picker = button;
                    }}
                    snapshot={current()}
                    disabled={busy()}
                    request={request}
                    refresh={refresh}
                  />
                )}
              </Show>
              <div class="composer-actions">
                <QueueHint
                  busy={busy()}
                  queue={
                    !!(
                      canSend() &&
                      !retry() &&
                      !hold() &&
                      (busy() || current().activeTurn)
                    )
                  }
                  last={
                    canStop() && current().state === "running"
                      ? progress()?.activityAt
                      : undefined
                  }
                />
                <Show when={canStop()}>
                  <MessageButton
                    stop
                    label="Stop reply"
                    disabled={!active() || busy()}
                    run={() => void mutate(true)}
                  />
                </Show>
                <Show when={canSend()}>
                  <ImageFilePicker
                    disabled={!active() || busy() || retry()}
                    add={intakeFiles.add}
                  />
                </Show>
                <Show
                  when={
                    canSend() &&
                    (attached() || draft().trim() || !current().activeTurn)
                  }
                >
                  <MessageButton
                    disabled={!enabled()}
                    run={() => void mutate(false)}
                    label={sendLabel()}
                  />
                </Show>
              </div>
            </section>
          </>
        )}
      </Show>
    </section>
  );
}
