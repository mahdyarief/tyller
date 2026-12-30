import type { ChatSnapshot_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { createMemo, For, Show } from "solid-js";
import type { CoordinatorChatProps } from "../CoordinatorChat";
import { HistoryRow } from "./HistoryRow";
import { fallbackStatus } from "./history";
import { recovery } from "./ReplyProgress";
import type { useConversation } from "./useConversation";
import { Welcome } from "./Welcome";
export function ConversationLog(
  props: CoordinatorChatProps & {
    state: ReturnType<typeof useConversation>;
    current: ChatSnapshot_Serialize;
    openPicker: () => void;
  },
) {
  const {
    scope,
    busy,
    writable,
    saved: { draft, edit: setDraft },
    memory,
    canApprove,
    canSend,
    retry,
    enabled,
    newest,
    answered,
    next,
    replies,
    questions,
    canEnd,
    resume,
    resuming,
    view,
  } = props.state;
  const {
    setLog,
    displayed,
    viewed,
    paging,
    active,
    older,
    access,
    progress,
    wake,
    composer,
    search,
    history,
    latest,
  } = view;
  const current = () => props.current;
  const room = () => current().chats;
  const pending = () =>
    room()?.items.find((item) => item.id === room()?.current)?.pending;
  const waiting = (turn?: string | null) => !!turn && pending()?.includes(turn);
  const hidden = createMemo(() => {
    const present = new Set(
      displayed()
        .filter((r) => !r.ask && r.state === "uncertain" && !r.previousFailure)
        .map((r) => r.record.turn),
    );
    return room()?.interruptions?.filter(([turn]) => !present.has(turn)) ?? [];
  });
  return (
    <div class="relative mx-auto min-h-0 min-w-0 w-full max-w-3xl flex-1">
      <div
        ref={setLog}
        role="log"
        aria-label="Chat history"
        aria-live="off"
        class="h-full select-text overflow-y-auto [overflow-anchor:none]"
      >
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
              <Welcome
                ready={!!canSend()}
                examples={!draft() && !busy() && !retry()}
                fill={(text) => {
                  setDraft(text);
                  composer()?.focus();
                }}
              />
            }
          >
            {(row) => (
              <Show when={!row().ask} fallback={<questions.At row={row()} />}>
                <HistoryRow
                  canApprove={canApprove()}
                  scope={scope}
                  visible={(props.focused ?? 1) > 0}
                  memory={memory}
                  agents={access()?.agents}
                  row={row()}
                  session={props.session}
                  liveContext={
                    current().activeTurn === row().record.turn
                      ? progress()?.context
                      : undefined
                  }
                  activity={
                    current().activeTurn === row().record.turn
                      ? progress()?.activity
                      : undefined
                  }
                  activityAt={
                    current().activeTurn === row().record.turn
                      ? progress()?.activityAt
                      : undefined
                  }
                  review={wake()?.follow?.pending.find(
                    (r) => String(r.task) === row().worker?.task,
                  )}
                  resume={active() && canSend() ? resume : undefined}
                  resumeDisabled={
                    !!current().activeTurn ||
                    resuming() ||
                    waiting(row().record.turn)
                  }
                  next={
                    row() === newest() &&
                    !current().activeTurn &&
                    !retry() &&
                    enabled("next")
                      ? next
                      : undefined
                  }
                  newest={row() === answered()}
                  reply={
                    canSend() && !retry()
                      ? () => replies.start(row())
                      : undefined
                  }
                  reveal={replies.reveal}
                  compose={canSend() ? () => composer()?.focus() : undefined}
                  switchAgent={
                    access()?.rights.manage &&
                    access()?.rights.send &&
                    writable()
                      ? () => props.openPicker()
                      : undefined
                  }
                />
              </Show>
            )}
          </For>
          <For each={hidden()} keyed={(cut) => cut[0]}>
            {(cut) => (
              <div class="flex flex-wrap items-center gap-2 py-2 text-xs">
                <span>
                  Interrupted reply #{cut()[1]} ·{" "}
                  {recovery(cut()[2] ?? "interrupted", current().engine)}
                </span>
                <Show when={active() && canSend()}>
                  <Button
                    variant="outline"
                    size="sm"
                    class="pointer-coarse:min-h-11"
                    disabled={
                      resuming() || !!current().activeTurn || waiting(cut()[0])
                    }
                    onClick={() => void resume(cut()[0])}
                  >
                    Continue
                  </Button>
                </Show>
              </div>
            )}
          </For>
          <Show when={canEnd() && !current().activeTurn}>
            <For each={room()?.interruptions} keyed={(cut) => cut[1]}>
              {(cut) => (
                <Disclosure
                  class="text-xs"
                  summaryClass="min-h-8 pointer-coarse:min-h-11"
                  summary={`End reply #${cut()[1]}…`}
                >
                  <p>
                    Actions may have run. Check Tasks and history. Ending skips
                    retry and leaves tasks unchanged.
                  </p>
                  <Show
                    when={!pending()?.length}
                    fallback={
                      <p>
                        Cancel queued messages in Conversations first. Their
                        text stays in history.
                      </p>
                    }
                  >
                    <Button
                      variant="outline"
                      class="pointer-coarse:min-h-11"
                      size="sm"
                      disabled={resuming()}
                      onClick={() => void resume(cut()[0], cut()[1])}
                    >
                      End without retrying
                    </Button>
                  </Show>
                </Disclosure>
              )}
            </For>
          </Show>
          <questions.Earlier />
          <Show when={!search.page() && fallbackStatus(current(), history())}>
            {(status) => (
              <p role="status" aria-live="off">
                {status()}
              </p>
            )}
          </Show>
        </div>
      </div>
      <latest.Jump />
    </div>
  );
}
