import { CodeEditor } from "@/features/editor/CodeEditor";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Disclosure } from "@/ui/disclosure";
import { IconButton } from "@/ui/icon-button";
import { Input } from "@/ui/input";
import { MarkdownViewToggle } from "@/ui/markdown-view-toggle";
import { Select } from "@/ui/select";
import { EditorView } from "@codemirror/view";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import { renderChatText } from "./ChatMarkdown";
import type { DocumentReply, Memory } from "./Memory";

function Preview(props: { text: string }) {
  let root!: HTMLDivElement;
  createEffect(
    () => props.text,
    (text) => {
      const controller = new AbortController();
      renderChatText(root, text, controller.signal);
      return () => controller.abort();
    },
  );
  return (
    <div
      ref={root}
      class="markdown-body select-text [overflow-wrap:anywhere]"
    />
  );
}

function title(id: string) {
  return id === "index"
    ? "Memory"
    : id === "instructions"
      ? "Instructions"
      : id;
}
function failure(error: unknown) {
  const code =
    typeof error === "object" && error && "code" in error ? error.code : error;
  return String(code).match(/memory_(conflict|secret|invalid)/)?.[1];
}

export default function MemoryEditor(props: {
  memory: Memory;
  document: string;
}) {
  const m = props.memory;
  const [doc, setDoc] = createSignal<DocumentReply>();
  const [id, setId] = createSignal(untrack(() => props.document));
  const [draft, setDraft] = createSignal("");
  const [editing, edit] = createSignal(false);
  const [preview, setPreview] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [message, say] = createSignal("");
  const [conflict, setConflict] = createSignal(false);
  const [compare, setCompare] = createSignal(false);
  const [by, setBy] = createSignal("");
  const [discard, setDiscard] = createSignal(false);
  const [topic, setTopic] = createSignal("");
  const limit = () =>
    id() === "index" ? 24576 : id() === "instructions" ? 2048 : 8192;
  const bytes = () => new TextEncoder().encode(draft()).length;
  const canSave = () =>
    editing() && m.writable() && !busy() && !conflict() && bytes() <= limit();
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  function cancel() {
    edit(false);
    setDraft(doc()?.text ?? "");
    say("");
    setConflict(false);
    setCompare(false);
    setDiscard(false);
  }
  async function load(document: string, save = false, keep = false) {
    const current = doc();
    if (busy() || (save && (!canSave() || !current))) return;
    setBusy(true);
    say("");
    const generation = m.generation();
    try {
      const data = await m.request(
        save && current
          ? {
              kind: "memorySave",
              generation,
              document,
              text: draft(),
              revision: current.revision,
            }
          : { kind: "memoryRead", generation, document },
      );
      if (disposed) return;
      if (data.kind !== "memory" || data.document !== document) throw Error();
      setDoc(data);
      setId(document);
      setBy(m.observe(data));
      setConflict(false);
      setCompare(keep);
      setTopic("");
      setDiscard(false);
      if (!keep) {
        setDraft(data.text);
        edit(false);
      }
      if (save) m.refresh();
    } catch (error) {
      if (disposed) return;
      const reason = failure(error);
      if (reason === "conflict") setConflict(true);
      else
        say(
          reason === "secret"
            ? "Remove sensitive information before saving."
            : reason === "invalid"
              ? "Check the topic name, format and size. Each fact can use up to 512 bytes."
              : "Memory unavailable. Check your connection and permissions.",
        );
    } finally {
      if (!disposed) setBusy(false);
    }
  }
  createEffect(() => props.document, (document) => { void load(document); });
  return (
    <Dialog
      wide
      class="gap-3 p-4"
      titleClass="leading-7"
      title={title(id())}
      description={m.space()}
      showCloseButton
      onDismiss={() => {
        if (busy() && editing()) return;
        if (editing() && draft() !== doc()?.text) setDiscard(true);
        else m.open("");
      }}
    >
      <div class="grid min-w-0 grid-cols-1 gap-3 text-sm">
        <Show when={doc()}>
          {(current) => (
            <>
              <div class="flex flex-wrap items-center gap-2">
                <Select
                  label="Memory document"
                  class="max-w-full"
                  disabled={busy() || editing()}
                  value={id()}
                  options={[
                    ...new Set([
                      "index",
                      "instructions",
                      ...current().topics,
                      id(),
                    ]),
                  ].map((value) => ({ value, label: title(value) }))}
                  onChange={(next) => void load(next)}
                />
                <Show
                  when={
                    m.writable() && !editing() && current().topics.length < 16
                  }
                >
                  <Input
                    class="flex-1 basis-32"
                    placeholder="Topic name"
                    aria-label="Topic name"
                    value={topic()}
                    maxlength={40}
                    onInput={(e) => setTopic(e.currentTarget.value)}
                  />
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={
                      busy() ||
                      !/^[a-z0-9-]{1,40}$/.test(topic()) ||
                      ["index", "instructions"].includes(topic())
                    }
                    onClick={() => void load(topic())}
                  >
                    Open topic
                  </Button>
                </Show>
              </div>
              <p class="text-xs text-koma-dim">
                {bytes()} / {limit()} bytes ·{" "}
                {by() === "unknown"
                  ? "Last editor unknown"
                  : by() === "outside"
                    ? "Changed outside this chat"
                    : `Last changed by ${by()}`}
              </p>
              <Show when={current().legacy}>
                <p>
                  Private draft from earlier notes. Review before sharing with
                  this bot’s agents.
                </p>
              </Show>
              <Show when={id() === "index"}>
                <Disclosure
                  summary="What Forget changes"
                  summaryClass="pointer-coarse:min-h-11"
                >
                  <p class="text-xs text-koma-dim">
                    Deleting a note hides the same sequence of words from future
                    Coordinator history and task excerpts in this Space,
                    regardless of case or spacing. Reworded facts can still
                    appear.
                  </p>
                  <p class="mt-1 text-xs text-koma-dim">
                    Your chats and tasks stay intact. Forget cannot recall text
                    already sent to a model. A handoff without memory skips
                    notes once and keeps them saved.
                  </p>
                </Disclosure>
              </Show>
              <Show when={compare()}>
                <div class="max-h-32 overflow-auto">
                  <strong>Latest saved version</strong>
                  <Preview text={current().text} />
                </div>
                <p>Your draft is below. Saving replaces the latest version.</p>
              </Show>
              <Show
                when={editing()}
                fallback={
                  <div class="max-h-[45dvh] overflow-auto">
                    <Show
                      when={current().text}
                      fallback={
                        id() === "instructions"
                          ? "Describe this bot’s purpose and how it should work."
                          : "No notes yet."
                      }
                    >
                      <Preview text={current().text} />
                    </Show>
                  </div>
                }
              >
                <div class="relative min-h-10">
                  <MarkdownViewToggle
                    mode={preview() ? "rendered" : "raw"}
                    onChange={(mode) => setPreview(mode === "rendered")}
                  />
                </div>
                <Show when={preview()}>
                  <div class="max-h-[32dvh] overflow-auto">
                    <Preview text={draft()} />
                  </div>
                </Show>
                <div
                  hidden={preview()}
                  class="h-[32dvh] overflow-hidden rounded border border-koma-border"
                >
                  <CodeEditor
                    path="memory.md"
                    extension={EditorView.lineWrapping}
                    size={bytes()}
                    ariaLabel="Memory draft"
                    content={draft()}
                    readOnly={busy() || !m.writable()}
                    onChange={setDraft}
                    onSave={() => load(id(), true)}
                  />
                </div>
                <Show when={id() === "index" && draft() && m.writable()}>
                  <Disclosure summary="Delete a line">
                    <p class="text-xs text-koma-dim">
                      Save to forget a deleted note. You cannot undo this
                      deletion. A correction can still be undone.
                    </p>
                    <div class="max-h-36 overflow-auto">
                      <For each={draft().split("\n")}>
                        {(line, i) => (
                          <div class="flex items-center justify-between gap-2 [overflow-wrap:anywhere]">
                            <span>{line}</span>
                            <IconButton
                              label={`Delete line ${i() + 1}`}
                              icon={Delete02Icon}
                              disabled={busy()}
                              onClick={() =>
                                setDraft(
                                  draft()
                                    .split("\n")
                                    .filter((_, n) => n !== i())
                                    .join("\n"),
                                )
                              }
                            />
                          </div>
                        )}
                      </For>
                    </div>
                  </Disclosure>
                </Show>
              </Show>
              <div class="flex flex-wrap gap-2">
                <Show
                  when={editing()}
                  fallback={
                    <Show when={m.writable()} fallback="View only">
                      <Button
                        disabled={busy()}
                        onClick={() => {
                          setPreview(false);
                          edit(true);
                        }}
                      >
                        {current().legacy ? "Review and save" : "Edit"}
                      </Button>
                    </Show>
                  }
                >
                  <Button
                    disabled={!canSave()}
                    onClick={() => void load(id(), true)}
                  >
                    Save
                  </Button>
                  <Button variant="ghost" disabled={busy()} onClick={cancel}>
                    Cancel
                  </Button>
                </Show>
              </div>
            </>
          )}
        </Show>
        <Show when={busy()}>
          <p role="status">Working…</p>
        </Show>
        <Show when={message()}>
          <p role="alert">{message()}</p>
          <Show when={!doc()}>
            <Button onClick={() => void load(id())}>Retry</Button>
          </Show>
        </Show>
        <Show when={conflict()}>
          <p role="alert">
            Memory changed on another device. Your draft is still here.
          </p>
          <Button
            disabled={busy()}
            onClick={() => void load(id(), false, true)}
          >
            Reload and keep draft
          </Button>
        </Show>
        <Show when={discard()}>
          <Button
            variant="outline"
            disabled={busy()}
            onClick={() => m.open("")}
          >
            Discard draft and close
          </Button>
          <Button variant="ghost" onClick={() => setDiscard(false)}>
            Keep editing
          </Button>
        </Show>
      </div>
    </Dialog>
  );
}
