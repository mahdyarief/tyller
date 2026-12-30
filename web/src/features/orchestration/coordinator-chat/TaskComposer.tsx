import type { ChatReply_Serialize } from "@/core/bindings";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { Button } from "@/ui/button";
import { ImageFilePicker } from "@/ui/image-file-picker";
import { createEffect, createSignal, onCleanup, Show, untrack } from "solid-js";
import type { RulesPlace } from "../rules";
import { maySend } from "../taskReviews";
import { messageDraft } from "./attachments/draft";
import { intake } from "./attachments/intake";
import { ImageStrip } from "./attachments/Photo";
import { MessageButton, MessageInput } from "./Composer";
import { chatRequest } from "./chatRequest";
import { rejectionCode, rejectionReason } from "./draft";
import { taskDraft } from "./draftStorage";
import { PasteWarning, pasteWarning } from "./PasteWarning";
import { delivery } from "./taskDelivery";

export type TaskMessage = {
  /** The same words keep it, so a second try is no second message. */
  request: string;
  text: string;
  images?: string[];
  choiceRevision?: number;
  generation: number;
};

const uncertain = "Delivery uncertain. Your text is kept. Try again.";

type Props = {
  version?: number;
  createdAt?: number;
  scope: Parameters<typeof chatRequest>[0];
  /** What the draft belongs to. */
  about: string;
  label: string;
  placeholder: string;
  place?: RulesPlace;
  /** In bytes. */
  limit: number;
  disabled?: boolean;
  /** Moves the focus here, each time it changes. */
  focus?: boolean | number;
  send: (message: TaskMessage) => Promise<void>;
  /** Why the host refused, when this message can say it better. */
  refused?: (error: unknown) => string | undefined;
};
function identity(props: Props) {
  return JSON.stringify([
    props.scope.spaceId,
    props.scope.activationEpoch,
    props.about,
    props.createdAt,
  ]);
}
/** The composer of the chat, for words about one task. */
export default function TaskComposer(props: Props) {
  return (
    <Show keyed when={identity(props)}>
      {(_key: string) => <Editor {...props} />}
    </Show>
  );
}

function Editor(props: Props) {
  const scope = untrack(() => ({ ...props.scope }));
  const destination = untrack(() => identity(props));
  const transaction = untrack(() => delivery(scope, props.about));
  const remote = isRemoteWorkspace();
  const media = untrack(() =>
    messageDraft(scope, remote, taskDraft(props.about, props.createdAt)),
  );
  onCleanup(media.mount());
  const [chat, setChat] =
    createSignal<Extract<ChatReply_Serialize, { kind: "snapshot" }>>();
  const busy = transaction.busy;
  const [error, setError] = createSignal(
    media.version().uncertain ? uncertain : "",
  );
  let input!: HTMLTextAreaElement;
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  const current = () =>
    alive && transaction.current() && destination === identity(props);
  async function read() {
    try {
      const reply = await chatRequest(scope, { kind: "snapshot" });
      if (!current() || reply.kind !== "snapshot") return;
      const epoch = reply.snapshot.change.activationEpoch;
      if (epoch !== undefined && epoch !== scope.activationEpoch) return;
      setChat(reply);
      return reply;
    } catch {
      /* Sending says why. */
    }
  }
  createEffect(
    () => true,
    () => {
      void read();
    },
  );
  createEffect(
    () => props.focus,
    (wanted) => {
      if (wanted)
        queueMicrotask(() => {
          if (current()) input.focus();
        });
    },
  );
  const ready = () => maySend(chat()?.snapshot, chat()?.access ?? undefined);
  const support = () => chat()?.snapshot.imageSupport;
  const generation = () => chat()?.snapshot.change.generation ?? 0;
  const attached = () => media.items().length > 0;
  const warning = () => pasteWarning(media.draft(), props.limit);
  const [recovery, setRecovery] = createSignal(media.recovery);
  const blocked = () => {
    const saved = recovery();
    if (saved?.incomplete) return true;
    const retry = saved?.retry;
    return (
      !!retry &&
      !!chat() &&
      (retry.generation !== generation() ||
        retry.choiceRevision !== (chat()?.access?.choiceRevision ?? undefined))
    );
  };
  const open = () => !props.disabled && !busy() && !blocked();
  const files = intake(media, remote, generation, () => open() && ready());
  const enabled = () =>
    open() &&
    ready() &&
    !!media.draft().trim() &&
    !warning() &&
    media.items().every((item) => item.id) &&
    (!attached() || support() === "supported" || support() === "unknown");
  function edit(text: string) {
    setRecovery(undefined);
    setError("");
    media.edit(text);
  }
  async function send() {
    if (!current() || !enabled()) return;
    const version = props.version;
    const draft = media.version();
    const items = media.items();
    const deliver = props.send;
    const message: TaskMessage = {
      request: media.request(),
      text: media.draft().trim(),
      generation: generation(),
      choiceRevision: chat()?.access?.choiceRevision ?? undefined,
      ...(items.length ? { images: items.map((item) => item.id ?? "") } : {}),
    };
    if (!transaction.begin()) return;
    const refused = props.refused;
    setError("");
    try {
      const fresh = await read();
      if (!current()) return;
      if (!fresh) {
        setError("Couldn’t check access. Try again.");
        input.focus();
        return;
      }
      if (
        props.disabled ||
        props.version !== version ||
        !maySend(fresh.snapshot, fresh.access ?? undefined) ||
        draft !== media.version() ||
        items !== media.items() ||
        message.generation !== fresh.snapshot.change.generation ||
        message.choiceRevision !==
          (fresh.access?.choiceRevision ?? undefined) ||
        (items.length &&
          (message.choiceRevision == null ||
            !["supported", "unknown"].includes(
              fresh.snapshot.imageSupport ?? "",
            )))
      ) {
        setError("Not sent. Check the task, permissions and model.");
        input.focus();
        return;
      }
      if (props.about.startsWith("comment/")) media.submitted(message);
      await deliver(message);
      if (media.accepted(draft)) {
        media.clear();
        if (current()) setRecovery(undefined);
      }
    } catch (e) {
      const reason = refused?.(e) ?? rejectionReason(e);
      if (reason && !draft.uncertain && draft === media.version())
        media.refused();
      draft.uncertain ||= !reason;
      if (draft === media.version() && rejectionCode(e) === "memory_secret")
        media.rejected(media.draft());
      if (current() && draft === media.version()) {
        setError(reason ?? uncertain);
        queueMicrotask(() => {
          if (current()) input.focus();
        });
      }
    } finally {
      transaction.end();
    }
  }
  const phone = () => !!window.matchMedia?.("(max-width: 639px)")?.matches;
  return (
    <div class="grid min-w-0 gap-1">
      <div
        onDrop={files.drop}
        class="relative grid min-w-0 grid-cols-[minmax(0,1fr)_auto] items-center gap-1 rounded-lg border border-koma-border bg-koma-bg p-1 focus-within:border-koma-accent focus-within:ring-2 focus-within:ring-koma-accent/25"
      >
        <ImageStrip
          draft={media}
          support={support()}
          disabled={!open()}
          generation={generation()}
        />
        <MessageInput
          intake={files}
          inputRef={(el) => {
            input = el;
          }}
          label={props.label}
          placeholder={props.placeholder}
          connected
          draft={media.draft()}
          edit={edit}
          phone={phone}
          readonly={!open()}
          context={{ recall: () => false, manage: false, place: props.place }}
          submit={() => void send()}
        />
        <div class="order-last col-start-2 ml-auto flex items-center">
          <ImageFilePicker disabled={!open() || !ready()} add={files.add} />
          <MessageButton
            label="Send"
            disabled={!enabled()}
            run={() => void send()}
          />
        </div>
      </div>
      <Show when={busy() && props.about.startsWith("comment/")}>
        <p role="status">Sending comment…</p>
      </Show>
      <PasteWarning issue={warning()} limit={props.limit} />
      <Show when={chat() && !ready()}>
        <p role="status" class="text-koma-dim">
          The Coordinator cannot take a message now. Check its agent in the
          chat.
        </p>
      </Show>
      <Show when={blocked()}>
        <p role="alert">
          Delivery uncertain. Check the task before discarding this draft. The
          original context is unavailable.
        </p>
        <Button
          variant="ghost"
          class="justify-self-start max-sm:min-h-11"
          disabled={busy()}
          onClick={() => {
            media.accepted();
            media.clear();
            setRecovery(undefined);
            setError("");
            input.focus();
          }}
        >
          Discard draft
        </Button>
      </Show>
      <Show when={!blocked() && error()}>
        {(text) => (
          <p role="alert" class="text-destructive">
            {text()}
          </p>
        )}
      </Show>
    </div>
  );
}
