import type { ChatAction, ChatReply_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { createSignal, Show } from "solid-js";
import type { TaskItem } from "../workerSessionModel";
import { acceptedTurn } from "./chatRequest";
import { rejectionReason } from "./draft";
import type { HistoryEntry } from "./history";

export interface NextStepActions {
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
  choice: () => number | undefined;
  generation: () => number | undefined;
  tasks: () => TaskItem[] | undefined;
  /** Adds the text to the message box and moves there. */
  edit: (text: string) => void;
  focus: () => void;
}

/** The row whose offer can still be current: the newest reply of this conversation. */
export function newestReply(rows: HistoryEntry[]) {
  return rows
    .filter((row) => (row.record.turn && !row.worker) || row.record.item.kind === "newConversation")
    .at(-1);
}

/** The next step the host bound to a finished reply. Prose never becomes one. */
export function nextStep(row: HistoryEntry) {
  if (row.state !== "completed") return;
  for (const { item, source, turn } of row.events) {
    if (source !== "bot" || item.kind !== "effectEnded" || !item.success || !item.receipt) continue;
    try {
      const next = JSON.parse(item.receipt)?.next;
      if (turn && next?.turn === turn && typeof next.request === "string" && next.request &&
        [next.task, next.revision, next.generation].every(Number.isInteger))
        return next as { turn: string; task: number; revision: number; generation: number; request: string };
    } catch { /* Not an offer. */ }
  }
}

// Sent or dismissed on this client. A row can unmount while the chat stays open.
const closed = new Set<string>();

export function NextStep(props: { row: HistoryEntry; actions: NextStepActions }) {
  const [hidden, hide] = createSignal("");
  const [sending, setSending] = createSignal(false);
  const [error, setError] = createSignal("");
  // Signals settle after the event, so a double click needs a plain flag.
  let pending = false;
  const offer = () => {
    const next = nextStep(props.row);
    if (!next || hidden() === next.turn || closed.has(next.turn)) return;
    if (next.generation !== props.actions.generation()) return;
    const task = props.actions.tasks()?.find(({ id }) => id === next.task);
    return !task || task.revision === next.revision ? next : undefined;
  };
  function close(turn: string) {
    closed.add(turn);
    hide(turn);
  }
  async function run() {
    const next = offer();
    if (!next || pending) return;
    pending = true;
    setSending(true);
    setError("");
    const action = {
      kind: "sendMessage" as const,
      request: `next/${next.turn}`,
      text: next.request,
      generation: next.generation,
      choiceRevision: props.actions.choice(),
    };
    try {
      acceptedTurn(action, await props.actions.request(action));
      close(next.turn);
      props.actions.focus();
    } catch (cause) {
      const reason = rejectionReason(cause);
      const stale = reason === rejectionReason("stale_context");
      // The key stays the same, so trying again cannot send it twice.
      setError(stale ? "This suggestion is out of date. Edit it first." : reason ?? "Not confirmed. Try again.");
    } finally {
      pending = false;
      setSending(false);
      props.actions.refresh();
    }
  }
  return (
    <Show when={offer()}>
      {(next) => (
        <div role="group" aria-label="Suggested next step" class="mt-1 flex flex-col gap-2 rounded-lg border border-koma-border p-2">
          <span class="text-koma-dim">Next step · Task #{next().task}</span>
          <p class="whitespace-pre-wrap">{next().request}</p>
          <div class="flex flex-wrap items-center gap-2">
            <Button size="sm" class="max-sm:min-h-11" disabled={sending()} onClick={() => void run()}>Do it</Button>
            <Button size="sm" variant="outline" class="max-sm:min-h-11" disabled={sending()} onClick={() => {
              const { turn, request } = next();
              close(turn);
              props.actions.edit(request);
            }}>Edit first</Button>
            <Button size="sm" variant="ghost" class="max-sm:min-h-11" disabled={sending()} onClick={() => {
              close(next().turn);
              props.actions.focus();
            }}>Dismiss</Button>
            <Show when={error()}><span role="alert">{error()}</span></Show>
          </div>
        </div>
      )}
    </Show>
  );
}
