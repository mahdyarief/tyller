import type { ChatAccess_Serialize, ChatReply_Serialize, ChatSnapshot_Serialize, FollowReview, FollowReview_Serialize } from "@/core/bindings";
import { keyedTopic } from "@/core/keyedTopic";
import * as state from "@/core/state";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { chatRequest } from "./coordinator-chat/chatRequest";
import type { TaskItem, WorkerSession } from "./WorkerPanel";

type Snapshot = Extract<ChatReply_Serialize, { kind: "snapshot" }>;

/** An unreviewed report on a task card. The note is empty until the Coordinator was read once. */
export type TaskReview = {
  note: string;
  /** Asks the Coordinator to review it. Missing when this person may not. */
  ask?: () => void;
  busy?: boolean;
};

export function maySend(snapshot?: ChatSnapshot_Serialize, access?: ChatAccess_Serialize) {
  return !!snapshot && !snapshot.readOnly && snapshot.canAssign === true && snapshot.available &&
    (access?.ready ?? true) && (access?.rights.send ?? true);
}

/** Why a report still waits. The host tells the reason when it knows one. */
export function reviewNote(review: FollowReview) {
  if (review.reviewing) return "Coordinator reviewing…";
  if (review.waiting) return "Coordinator reviews it next.";
  if (review.paused) return "Not reviewed yet. Automatic reviews paused after three tries.";
  return review.reason ? `Not reviewed yet. ${review.reason}.` : "Not reviewed yet.";
}

const listed = (task: TaskItem) =>
  (task.status === "waiting" || task.status === "needs_you") && !task.reason && !!task.runs?.length;

/** The open reviews of the Coordinator, read only while a listed task waits. */
export function createTaskReviews(session: WorkerSession) {
  const scope = session.scope;
  const connection = state.useStateStreamToken();
  const [reply, setReply] = createSignal<Snapshot>();
  const [read, setRead] = createSignal(false);
  const [asking, setAsking] = createSignal<number>();
  const [refused, setRefused] = createSignal<number>();
  const waits = createMemo(() => (session.catalog()?.tasks ?? [])
    .filter(listed)
    .map((task) => `${task.id}:${task.revision}`).join());
  const topic = keyedTopic(
    () => waits() ? scope.spaceId : undefined,
    (id) => state.useTopic(`chat:${id}`) as { value?: { revision?: number; generation?: number } },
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
      if (!disposed) setReply(next?.kind === "snapshot" ? next : undefined);
    } catch {
      if (!disposed) setReply(undefined);
    } finally {
      loading = false;
      if (!disposed) setRead(true);
      if (again) refresh();
    }
  }
  createEffect(
    () => [waits(), connection(), topic()?.value?.revision, topic()?.value?.generation] as const,
    ([waiting]) => {
      if (waiting) refresh(reply() ? 1000 : 0);
    },
  );
  async function ask({ task, seq }: FollowReview_Serialize, generation: number) {
    if (asking() !== undefined) return;
    setAsking(task);
    setRefused(undefined);
    try {
      await chatRequest(scope, { kind: "continueWorker", task, seq, generation });
    } catch {
      setRefused(task);
    } finally {
      setAsking(undefined);
      refresh(0);
    }
  }
  /** Sends the person's words about a task to the Coordinator, when this person may. */
  function tell(task: TaskItem) {
    const current = reply();
    if (!listed(task) || !current || !maySend(current.snapshot, current.access ?? undefined)) return;
    const { generation } = current.snapshot.change;
    return async (text: string, request: string) => {
      await chatRequest(scope, { kind: "instructTask", task: task.id, text, request, generation });
      refresh(0);
    };
  }
  function review(task: TaskItem): TaskReview | undefined {
    if (!listed(task)) return;
    if (!read()) return { note: "" };
    const current = reply();
    const open = current?.wake?.follow?.pending.find((item) => item.task === task.id);
    if (!current || !open) return;
    const { snapshot, access } = current;
    const note = reviewNote(open);
    if (open.reviewing || open.waiting || !maySend(snapshot, access ?? undefined))
      return { note };
    const busy = !!snapshot.activeTurn;
    let line = busy ? "Not reviewed yet. The Coordinator is busy with another reply." : note;
    if (refused() === task.id) line = "Could not start the review. Try again.";
    return {
      note: line,
      busy: busy || asking() !== undefined,
      ask: () => void ask(open, snapshot.change.generation),
    };
  }
  return { review, tell };
}
