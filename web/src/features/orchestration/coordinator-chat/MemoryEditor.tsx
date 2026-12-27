import { EditorView } from "@codemirror/view";
import { MarkdownViewToggle } from "@/ui/markdown-view-toggle";
import { Select } from "@/ui/select";
import { CodeEditor } from "@/features/editor/CodeEditor";
import type { HastNode } from "@/features/markdown/lib/assetPath";
import { parseMarkdown } from "@/features/markdown/markdownContent";
import { renderMarkdown } from "@/features/markdown/renderMarkdown";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import type { DocumentReply, Memory } from "./Memory";

const safeTags = new Set(
  "p h1 h2 h3 h4 h5 h6 strong em del ul ol li pre code br hr blockquote table thead tbody tr th td".split(
    " ",
  ),
);
function inert(node: HastNode): HastNode {
  if (node.type === "text") return node;
  if (node.tagName === "img")
    return { type: "text", value: String(node.properties?.alt ?? "") };
  return {
    type: node.type,
    tagName: node.tagName && safeTags.has(node.tagName) ? node.tagName : "span",
    children: node.children?.map(inert),
  };
}
function Preview(props: { text: string }) {
  let root!: HTMLDivElement;
  createEffect(
    () => props.text,
    (text) => {
      const controller = new AbortController();
      try {
        const { fragment } = renderMarkdown(inert(parseMarkdown(text)), {
          path: "",
          boundary: "",
          signal: controller.signal,
        });
        root.replaceChildren(fragment);
      } catch {
        root.textContent = text;
      }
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
      setBy(m.observe(data, save ? "you" : undefined));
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
                  <input
                    class="min-w-0 flex-1 rounded border border-koma-border p-2"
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
                  <div class="max-h-[45dvh] min-h-28 overflow-auto">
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
                  <details>
                    <summary class="cursor-pointer">Delete a line</summary>
                    <div class="max-h-36 overflow-auto">
                      <For each={draft().split("\n")}>
                        {(line, i) => (
                          <div class="flex items-center justify-between gap-2 [overflow-wrap:anywhere]">
                            <span>{line}</span>
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={busy()}
                              aria-label={`Delete line ${i() + 1}`}
                              onClick={() =>
                                setDraft(
                                  draft()
                                    .split("\n")
                                    .filter((_, n) => n !== i())
                                    .join("\n"),
                                )
                              }
                            >
                              Delete
                            </Button>
                          </div>
                        )}
                      </For>
                    </div>
                  </details>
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
