import type { ChatReply_Serialize } from "@/core/bindings";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { ImageFilePicker } from "@/ui/image-file-picker";
import { createEffect, createSignal, onCleanup, Show, untrack } from "solid-js";
import { newRequestId } from "../approveGroup";
import type { RulesPlace } from "../rules";
import { maySend } from "../taskReviews";
import { messageDraft } from "./attachments/draft";
import { intake } from "./attachments/intake";
import { ImageStrip } from "./attachments/Photo";
import { MessageButton, MessageInput } from "./Composer";
import { chatRequest } from "./chatRequest";
import { rejectionReason } from "./draft";
import { PasteWarning, pasteWarning } from "./PasteWarning";

export type TaskMessage = {
  /** The same words keep it, so a second try is no second message. */
  request: string;
  text: string;
  images?: string[];
  choiceRevision?: number;
  generation: number;
};

/** The composer of the chat, for words about one task. */
export default function TaskComposer(props: {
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
}) {
  const scope = untrack(() => props.scope);
  const remote = isRemoteWorkspace();
  const media = untrack(() => messageDraft(scope, remote, props.about));
  onCleanup(media.mount());
  const [chat, setChat] = createSignal<Extract<ChatReply_Serialize, { kind: "snapshot" }>>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  let input!: HTMLTextAreaElement;
  let alive = true;
  onCleanup(() => { alive = false; });
  let request = "";
  async function read() {
    try {
      const reply = await chatRequest(scope, { kind: "snapshot" });
      if (alive && reply.kind === "snapshot") setChat(reply);
    } catch { /* Sending says why. */ }
  }
  createEffect(() => true, () => { void read(); });
  createEffect(() => props.focus, (wanted) => {
    if (wanted) queueMicrotask(() => input.focus());
  });
  const ready = () => maySend(chat()?.snapshot, chat()?.access ?? undefined);
  const support = () => chat()?.snapshot.imageSupport;
  const generation = () => chat()?.snapshot.change.generation ?? 0;
  const attached = () => media.items().length > 0;
  const warning = () => pasteWarning(media.draft(), props.limit);
  const open = () => !props.disabled && !busy();
  const files = intake(media, remote, generation, () => open() && ready());
  const enabled = () => open() && ready() && !!media.draft().trim() && !warning() &&
    media.items().every((item) => item.id) &&
    (!attached() || support() === "supported" || support() === "unknown");
  function edit(text: string) {
    request = "";
    media.edit(text);
  }
  async function send() {
    if (!enabled()) return;
    setBusy(true);
    setError("");
    try {
      // Another agent or model may have been chosen since this was opened.
      await read();
      request ||= newRequestId();
      await props.send({
        request,
        text: media.draft().trim(),
        generation: generation(),
        choiceRevision: chat()?.access?.choiceRevision ?? undefined,
        ...(attached() ? { images: media.items().map((item) => item.id ?? "") } : {}),
      });
      request = "";
      media.accepted();
      media.clear();
    } catch (e) {
      if (alive) setError(props.refused?.(e) ?? rejectionReason(e) ?? "Not sent. Your text is kept. Try again.");
    } finally {
      if (alive) setBusy(false);
    }
  }
  const phone = () => !!window.matchMedia?.("(max-width: 639px)")?.matches;
  return (
    <div class="grid min-w-0 gap-1">
      <div onDrop={files.drop}
        class="relative grid min-w-0 grid-cols-[minmax(0,1fr)_auto] items-center gap-1 rounded-lg border border-koma-border bg-koma-bg p-1 focus-within:border-koma-accent focus-within:ring-2 focus-within:ring-koma-accent/25">
        <ImageStrip draft={media} support={support()} disabled={!open()} generation={generation()} />
        <MessageInput intake={files} inputRef={(el) => { input = el; }} label={props.label} placeholder={props.placeholder}
          connected draft={media.draft()} edit={edit} phone={phone} readonly={!open()}
          context={{ recall: () => false, manage: false, place: props.place }} submit={() => void send()} />
        <div class="order-last col-start-2 ml-auto flex items-center">
          <ImageFilePicker disabled={!open() || !ready()} add={files.add} />
          <MessageButton label="Send" disabled={!enabled()} run={() => void send()} />
        </div>
      </div>
      <PasteWarning issue={warning()} limit={props.limit} />
      <Show when={chat() && !ready()}>
        <p role="status" class="text-koma-dim">The Coordinator cannot take a message now. Check its agent in the chat.</p>
      </Show>
      <Show when={error()}>{(text) => <p role="alert" class="text-destructive">{text()}</p>}</Show>
    </div>
  );
}
