import type {
  ChatAction,
  ChatReply_Serialize,
  ChatSnapshot_Serialize,
} from "@/core/bindings";
import { Button } from "@/ui/button";
import { Popover } from "@/ui/popover";
import { createSignal, For, onCleanup, Show } from "solid-js";

type Chats = NonNullable<ChatSnapshot_Serialize["chats"]>;
type Item = Chats["items"][number];

function detail(item: Item, home: string) {
  const hints = [];
  if (item.archived) return "Archived";
  if (item.id === home) hints.push("Home");
  if (item.state === "running")
    hints.push(item.running?.length === 2 ? "2 working" : "Working");
  if (item.state === "awaitingApproval") hints.push("Needs approval");
  if (item.state === "uncertain") hints.push("Interrupted");
  if (item.state === "failed") hints.push("Failed");
  if (item.queued) hints.push(`${item.queued} queued`);
  return hints.join(" · ");
}

export function ChatSwitcher(props: {
  chats: Chats;
  manage: boolean;
  select: (id: string) => void;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
}) {
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal("");
  const [moving, setMoving] = createSignal(false);
  let live = true;
  let sending = false;
  onCleanup(() => {
    live = false;
  });
  const current = () =>
    props.chats.items.find((item) => item.id === props.chats.current);
  const canMove = () =>
    props.chats.items.some(
      (item) => !item.archived && item.id !== props.chats.current,
    );
  const name = (id: string) =>
    `Chat ${props.chats.items.findIndex((item) => item.id === id) + 1}`;
  const origin = (turn: string) =>
    name(turn.includes(".") ? turn.split(".")[0] : "base");
  function change(close: () => void, id: string) {
    close();
    props.select(id);
  }
  async function edit(close: () => void, action: ChatAction) {
    if (
      sending ||
      (action.kind === "stop" ? !props.chats.stopGeneration : !props.manage)
    )
      return;
    sending = true;
    setPending(true);
    setError("");
    try {
      const result = await props.request(action);
      if (!live) return;
      if (action.kind === "stop" && result.kind === "changed") return;
      if (result.kind !== "located" || !result.chatId) throw Error();
      change(close, result.chatId);
    } catch (e) {
      if (live)
        setError(
          String(e).includes("chat_limit")
            ? "This Space has reached its conversation limit."
            : "Couldn’t confirm the change. Check the list and your access before retrying.",
        );
    } finally {
      sending = false;
      if (live) {
        setPending(false);
        props.refresh();
      }
    }
  }
  const row =
    "h-auto min-h-7 w-full justify-start gap-2 py-1 text-left text-xs whitespace-normal wrap-anywhere max-sm:min-h-11 pointer-coarse:min-h-11";
  return (
    <Popover
      label="Conversations"
      align="end"
      initialFocus="button:not(:disabled)"
      class="w-72 max-w-[calc(100vw-1rem)] gap-1 p-2 text-xs"
      onOpen={() => {
        setMoving(false);
        setError("");
      }}
      trigger={(trigger) => (
        <Button
          variant="ghost"
          size="sm"
          class="max-sm:min-h-11"
          title="Switch conversations"
          aria-label={`Conversations · ${name(props.chats.current)}`}
          aria-haspopup="dialog"
          aria-expanded={trigger.open() ? "true" : "false"}
          aria-controls={trigger.open() ? trigger.id : undefined}
          onClick={trigger.toggle}
        >
          {name(props.chats.current)} ▾
        </Button>
      )}
    >
      {(close) => (
        <>
          <strong class="px-2 pt-1">
            {moving() ? "Hand off and archive" : "Conversations"}
          </strong>
          <Show when={moving()}>
            <p class="px-2 text-koma-dim">
              Move unfinished work and queued messages. Active replies finish
              first. Earlier messages stay here.
            </p>
          </Show>
          <div class="max-h-[40dvh] overflow-auto">
            <For each={props.chats.items} keyed={(item) => item.id}>
              {(item) => (
                <Show
                  when={
                    !moving() ||
                    (!item().archived && item().id !== props.chats.current)
                  }
                >
                  <Button
                    class={row}
                    variant="ghost"
                    disabled={pending()}
                    aria-current={
                      item().id === props.chats.current ? "true" : undefined
                    }
                    onClick={() => {
                      if (!moving()) return change(close, item().id);
                      void edit(close, {
                        kind: "handoffChat",
                        target: item().id,
                        revision: props.chats.revision,
                      });
                    }}
                  >
                    <span class="shrink-0">
                      {moving() && "Move to "}
                      {name(item().id)}
                    </span>
                    <span class="ml-auto whitespace-normal text-right text-koma-dim">
                      {detail(item(), props.chats.home)}
                    </span>
                  </Button>
                </Show>
              )}
            </For>
            <Show when={!moving() && props.chats.stopGeneration}>
              <For
                each={[
                  ...(current()?.running ?? []),
                  ...(current()?.pending ?? []),
                ]}
              >
                {(turn, index) => {
                  const running = () => current()?.running?.length ?? 0;
                  return (
                    <Button
                      variant="ghost"
                      class={row}
                      disabled={pending()}
                      onClick={() =>
                        void edit(close, {
                          kind: "stop",
                          generation: props.chats.stopGeneration ?? 0,
                          turn,
                        })
                      }
                    >
                      {index() < running()
                        ? `Stop reply from ${origin(turn)}`
                        : `Cancel queued message ${index() - running() + 1}`}
                    </Button>
                  );
                }}
              </For>
            </Show>
          </div>
          <Show when={props.manage && !current()?.archived}>
            <Show
              when={!moving()}
              fallback={
                <Button
                  variant="ghost"
                  class={row}
                  disabled={pending()}
                  onClick={() => setMoving(false)}
                >
                  Cancel
                </Button>
              }
            >
              <Button
                variant="ghost"
                class={row}
                disabled={pending()}
                onClick={() =>
                  void edit(close, {
                    kind: "createChat",
                    revision: props.chats.revision,
                  })
                }
              >
                New chat
              </Button>
              <Show when={props.chats.home !== props.chats.current}>
                <Button
                  variant="ghost"
                  class={row}
                  disabled={pending()}
                  onClick={() =>
                    void edit(close, {
                      kind: "makeHome",
                      revision: props.chats.revision,
                    })
                  }
                >
                  Make this Home
                </Button>
              </Show>
              <Show when={canMove()}>
                <Button
                  variant="ghost"
                  class={row}
                  disabled={pending()}
                  onClick={() => setMoving(true)}
                >
                  Hand off and archive…
                </Button>
              </Show>
            </Show>
          </Show>
          <Show when={error()}>
            <p class="px-2 text-destructive" role="alert">
              {error()}
            </p>
          </Show>
        </>
      )}
    </Popover>
  );
}
