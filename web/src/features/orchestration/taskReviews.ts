import type { ChatAccess_Serialize, ChatAction, ChatReply_Serialize, ChatSnapshot_Serialize, FollowReview, WorkerAsk } from "@/core/bindings";
import { keyedTopic } from "@/core/keyedTopic";
import * as state from "@/core/state";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { chatRequest } from "./coordinator-chat/chatRequest";
import { canRead, pullRows, pullSummary } from "./taskChecks";
import type { Run, TaskItem, WorkerSession } from "./WorkerPanel";

type Snapshot = Extract<ChatReply_Serialize, { kind: "snapshot" }>;

/** An unreviewed report on a task card. The note is empty until the Coordinator was read once. */
export type TaskReview = {
  note: string;
  /** Asks the Coordinator to review it. Missing when this person may not. */
  ask?: () => void;
  busy?: boolean;
  /** What the button says when it is no review, and its full wording. */
  label?: string;
  name?: string;
};

export function maySend(snapshot?: ChatSnapshot_Serialize, access?: ChatAccess_Serialize) {
  return !!snapshot && !snapshot.readOnly && snapshot.canAssign === true && snapshot.available &&
    (access?.ready ?? true) && (access?.rights.send ?? true);
}

/** Why a report still waits. The host tells the reason when it knows one. */
export function reviewNote(review: FollowReview) {
  if (review.reviewing) return "Coordinator reviewing…";
  if (review.waiting) return review.reason ? `Coordinator reviews it by itself. ${review.reason}.` : "Coordinator reviews it next.";
  if (review.paused) return "Three automatic reviews left it open. Tyller asks you how to go on.";
  return review.reason ? `Not reviewed yet. ${review.reason}.` : "Not reviewed yet.";
}

const SILENT_MS = 600_000;
const ASKS: Partial<Record<WorkerAsk["state"], string>> = {
  sent: "Follow-up sent, not read by the worker yet.",
  read: "The worker read the follow-up. No answer yet.",
  exited: "The worker ended before it answered the follow-up.",
  stopped: "Stopped before it answered the follow-up.",
};

/** What a worker still owes. Ten minutes without any activity are called out. */
export function askNote(ask: WorkerAsk, run: Run | undefined, now: number) {
  const line = ASKS[ask.state] ?? "";
  if (ask.state !== "sent" && ask.state !== "read") return line;
  // A running worker without a confirmed silence still prints.
  if (run?.status === "running" && run.quietSince == null) return line;
  const silent = now - Math.max(ask.activeAt, run?.quietSince ?? 0);
  return silent < SILENT_MS ? line : `${line} No activity for ${Math.floor(silent / 60_000)} min.`;
}

const listed = (task: TaskItem) =>
  (task.status === "waiting" || task.status === "needs_you") && !task.reason && !!task.runs?.length;

/** The open reviews of the Coordinator, read only while a listed task waits or its worker still owes an answer. */
export function createTaskReviews(session: WorkerSession) {
  const scope = session.scope;
  const connection = state.useStateStreamToken();
  const [reply, setReply] = createSignal<Snapshot>();
  const [read, setRead] = createSignal(false);
  const [asking, setAsking] = createSignal<number>();
  const [refused, setRefused] = createSignal<number>();
  const owed = (task: TaskItem) => reply()?.wake?.follow?.asked.find((item) => item.task === task.id);
  const owing = (task: TaskItem) => task.status === "in_progress" && !!owed(task);
  const waits = createMemo(() => (session.catalog()?.tasks ?? [])
    .filter((task) => listed(task) || owing(task))
    .map((task) => `${task.id}:${task.revision}`).join());
  const topic = keyedTopic(
    () => waits() ? scope.spaceId : undefined,
    (id) => state.useTopic(`chat:${id}`) as { value?: { revision?: number; generation?: number; asks?: number } },
  );
  let timer: ReturnType<typeof setTimeout> | undefined;
  let loading = false, again = false, disposed = false;
  onCleanup(() => {
    disposed = true;
    clearTimeout(timer);
  });
  // A streamed reply changes the chat many times a second.
  function refresh(delay = 1000) {
    if (disposed) return;
    if (loading) again = true;
    else timer ??= setTimeout(() => {
      timer = undefined;
      void load();
    }, delay);
  }
  async function load() {
    loading = true;
    again = false;
    try {
      const next = await chatRequest(scope, { kind: "snapshot" });
      if (!disposed)
        setReply(
          next?.kind === "snapshot" &&
            next.snapshot.change.activationEpoch === scope.activationEpoch
            ? next
            : undefined,
        );
    } catch {
      if (!disposed) setReply(undefined);
    } finally {
      loading = false;
      if (!disposed) setRead(true);
      if (again) refresh();
    }
  }
  createEffect(
    () => [waits(), connection(), topic()?.value?.revision, topic()?.value?.generation, topic()?.value?.asks] as const,
    ([waiting]) => {
      if (waiting) refresh(reply() ? 1000 : 0);
    },
  );
  let acting = false;
  async function act(task: number, action: ChatAction) {
    if (acting || disposed || !connection()) return;
    acting = true;
    setAsking(task);
    setRefused(undefined);
    try {
      await chatRequest(scope, action);
    } catch {
      setRefused(task);
    } finally {
      acting = false;
      setAsking(undefined);
      refresh(0);
    }
  }
  /** The action and note must refer to the same outstanding pull request. */
  function pullHold(task: TaskItem, { wake, snapshot, access }: Snapshot): TaskReview | undefined {
    if (task.status !== "waiting") return;
    const outstanding = pullRows([task], wake?.pulls ?? [], wake).filter(
      (row) =>
        !row.foreign && (row.read?.stale || row.seen?.state !== "merged"),
    );
    const row = outstanding[0];
    if (!row) return;
    let note = pullSummary(row);
    if (row.seen?.state === "open" && !row.read?.stale)
      note = `Pull request #${row.number} was open when last read.`;
    if (outstanding.length > 1)
      note += ` Also waiting on ${outstanding
        .slice(1)
        .map((item) => `#${item.number}`)
        .join(", ")}.`;
    if (refused() === task.id) note = "GitHub could not be read. Try again.";
    if (!maySend(snapshot, access ?? undefined) || !canRead(row, wake))
      return { note };
    return {
      note,
      label: "Refresh",
      name: `Refresh pull request #${row.number}`,
      busy: asking() !== undefined,
      ask: () =>
        void act(task.id, { kind: "readPull", task: task.id, link: row.link }),
    };
  }
  function review(task: TaskItem): TaskReview | undefined {
    if (!listed(task)) return;
    if (!read()) return { note: "" };
    const current = reply();
    const open = current?.wake?.follow?.pending.find((item) => item.task === task.id);
    if (!current) return;
    if (!open) return pullHold(task, current);
    const { snapshot, access } = current;
    // Its card has a line of its own for the turn limit.
    const note = open.waiting && task.turnAt ? "" : reviewNote(open);
    if (open.reviewing || open.waiting || !maySend(snapshot, access ?? undefined))
      return { note };
    const busy = !!snapshot.activeTurn;
    let line = busy ? "Not reviewed yet. The Coordinator is busy with another reply." : note;
    if (refused() === task.id) line = "Could not start the review. Try again.";
    return {
      note: line,
      busy: busy || asking() !== undefined,
      ask: () => void act(task.id, {
        kind: "continueWorker", task: task.id, seq: open.seq, generation: snapshot.change.generation,
      }),
    };
  }
  const asked = (task: TaskItem) => listed(task) || owing(task) ? owed(task) : undefined;
  return { review, asked };
}
