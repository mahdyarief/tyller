import type { TaskEntry_Serialize as Entry } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { createSignal, onCleanup, Show } from "solid-js";
import { SentImages } from "./attachments/Photo";
import * as chat from "./chatRequest";

type Scope = Parameters<typeof chat.chatRequest>[0] & { chatId?: string };
export type MessageSource = { entry: number; turn: string; seq: number };
type Locate = (
  scope: Scope,
  source: Pick<MessageSource, "turn" | "seq">,
) => Promise<Scope>;

type Message = { scope: Scope; turn: string; text: string; ids: string[] };

// One journal in hosts without a chat selector. A multi-chat host must resolve
// the origin by turn and sequence before requesting the page.
const transport: typeof chat & { locateMessage?: Locate } = chat;
const locateMessage: Locate = async (scope, target) => {
  if ("locateMessage" in transport && transport.locateMessage)
    return transport.locateMessage(scope, target);
  if (scope.chatId) throw Error();
  return scope;
};

function request(task: number, entry: Entry) {
  if (!entry.key) return;
  if (entry.kind === "comment") return `comment/${task}/${entry.key}`;
  if (entry.kind === "answer" && entry.key.startsWith(`answer/${task}/`))
    return entry.key;
}

export async function originalMessage(
  scope: Scope,
  source: MessageSource,
  key: string,
  count: number,
  locate: Locate = locateMessage,
): Promise<Message> {
  const { seq, turn } = source;
  if (!Number.isSafeInteger(seq + 1) || seq < 1 || !turn) throw Error();
  const origin = await locate(scope, { seq, turn });
  if (
    origin.spaceId !== scope.spaceId ||
    origin.activationEpoch !== scope.activationEpoch
  )
    throw Error();
  const reply = await chat.chatRequest(origin, {
    kind: "page",
    before: seq + 1,
  });
  if (reply.kind !== "page") throw Error();
  const row = reply.page.records.find((record) => record.seq === seq);
  if (
    !row ||
    row.turn !== turn ||
    row.request !== key ||
    row.item.kind !== "user" ||
    row.item.images?.length !== count
  )
    throw Error();
  return { scope: origin, turn, text: row.item.text, ids: row.item.images };
}

export function TaskEvidenceMessage(props: {
  scope: Scope;
  task: number;
  entry: Entry;
  source?: MessageSource;
}) {
  const [message, setMessage] = createSignal<Message>();
  const [pending, setPending] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const label = () =>
    props.entry.images === 1 ? "1 image" : `${props.entry.images} images`;
  const key = () => request(props.task, props.entry);
  let trigger: HTMLButtonElement | undefined;
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  async function open() {
    const source = props.source;
    const id = key();
    if (!source || !id || pending()) return;
    const scope = { ...props.scope };
    setPending(true);
    setFailed(false);
    try {
      const result = await originalMessage(
        scope,
        source,
        id,
        props.entry.images ?? 0,
      );
      if (!disposed && source === props.source && key() === id)
        setMessage(result);
    } catch {
      if (!disposed) setFailed(true);
    } finally {
      if (!disposed) setPending(false);
    }
  }
  return (
    <Show
      when={props.source && key()}
      fallback={
        <p>{label()}, in the chat. The original message link is unavailable.</p>
      }
    >
      <Button
        ref={trigger}
        variant="link"
        size="xs"
        class="px-0 pointer-coarse:min-h-11"
        disabled={pending()}
        aria-label={`Open original message with ${label()}`}
        onClick={() => void open()}
      >
        {pending() ? "Opening message…" : `${label()} · Open message`}
      </Button>
      <Show when={failed()}>
        <p role="alert">
          This message is unavailable. Check your Space access or try again.
        </p>
      </Show>
      <Show when={message()}>
        {(m) => (
          <Dialog
            title="Original message"
            showCloseButton
            returnFocus={trigger}
            onDismiss={() => setMessage(undefined)}
          >
            <div class="max-h-[65dvh] min-w-0 overflow-auto whitespace-pre-wrap text-sm text-koma-fg [overflow-wrap:anywhere]">
              <SentImages
                scope={m().scope}
                turn={m().turn}
                text={m().text}
                ids={m().ids}
              />
            </div>
          </Dialog>
        )}
      </Show>
    </Show>
  );
}
