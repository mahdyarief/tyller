import type {
  ChatAction,
  ChatRecord_Serialize,
  ChatReply_Serialize,
} from "@/core/bindings";
import { Button } from "@/ui/button";
import {
  createMemo,
  createSignal,
  Loading,
  lazy,
  onCleanup,
  Show,
} from "solid-js";
import { memoryLabel } from "./history";

export type DocumentReply = Extract<ChatReply_Serialize, { kind: "memory" }>;
const Editor = lazy(() => import("./MemoryEditor"));

export function createMemory(options: {
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
  generation: () => number;
  writable: () => boolean;
  active: () => boolean;
  records: () => ChatRecord_Serialize[];
  space: () => string;
}) {
  const [opened, open] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [consumed, consume] = createSignal("");
  const [notice, notify] = createSignal("");
  const revisions = new Map<string, string>();
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  const latest = createMemo(() => {
    const records = options.records();
    for (let i = records.length - 1; i >= 0; i--)
      if (records[i].item.kind === "memoryUpdated") return records[i];
  });
  function observe(data: DocumentReply) {
    const previous = revisions.get(data.document);
    revisions.set(data.document, data.revision);
    if (data.author === "outside" && previous !== data.revision)
      notify("Memory changed outside this chat.");
    else if (previous !== data.revision) notify("");
    return data.author === "bot" ? "the bot" : (data.author ?? "unknown");
  }
  async function undo(undo: string) {
    if (!options.writable() || busy()) return;
    setBusy(true);
    notify("");
    try {
      const data = await options.request({
        kind: "memoryUndo",
        generation: options.generation(),
        undo,
      });
      if (disposed) return;
      if (data.kind !== "memory") throw Error();
      observe(data);
      consume(undo);
      notify("Memory update undone.");
      options.refresh();
    } catch {
      if (!disposed)
        notify(
          "Couldn’t undo this change. Open Memory to check the latest version.",
        );
    } finally {
      if (!disposed) setBusy(false);
    }
  }
  return {
    ...options,
    observe,
    opened,
    open,
    busy,
    consumed,
    latest,
    undo,
    notice,
  };
}

export type Memory = ReturnType<typeof createMemory>;

export function MemoryDialog(props: { memory: Memory }) {
  const m = props.memory;
  return (
    <>
      <Show when={m.notice()}>
        <p role="status" class="text-xs">
          {m.notice()}
        </p>
      </Show>
      <Show keyed when={m.active() && m.opened()}>
        {(document: string) => (
          <Loading fallback="Opening memory…">
            <Editor memory={m} document={document} />
          </Loading>
        )}
      </Show>
    </>
  );
}

export function MemoryRow(props: {
  memory: Memory;
  record: ChatRecord_Serialize;
}) {
  const m = props.memory;
  const item = () => props.record.item;
  const update = () => {
    const value = item();
    return value.kind === "memoryUpdated" ? value : undefined;
  };
  return (
    <Show when={update()}>
      {(change) => (
        <div class="flex flex-wrap items-center gap-1 text-xs text-koma-dim">
          <span>{memoryLabel(change()).filter(Boolean).join(": ")}</span>
          <Show when={change().author === "you" || change().author === "bot"}>
            <span>· {change().author === "you" ? "You" : "The bot"}</span>
          </Show>
          <Show
            when={
              change().undo &&
              change().undo !== m.consumed() &&
              (change().change === "tidied" || props.record.seq === m.latest()?.seq) &&
              m.writable()
            }
          >
            <Button
              size="sm"
              variant="ghost"
              disabled={m.busy()}
              onClick={() => void m.undo(change().undo)}
            >
              Undo
            </Button>
          </Show>
          <Button
            size="sm"
            variant="ghost"
            disabled={!m.active()}
            onClick={() => m.open(change().document)}
          >
            Open Memory
          </Button>
          <Show when={change().first}>
            <p class="w-full">
              Every agent selected for this bot receives its memory by default.
            </p>
          </Show>
        </div>
      )}
    </Show>
  );
}
