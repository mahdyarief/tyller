import type { Attention } from "./board/boardRequests";
import { DONE_STATES } from "./TaskRowModel";
import { statusLabel } from "./TaskStatus";
import type { Run, TaskItem } from "./WorkerPanel";

/** The badge of a result that nobody has checked yet. */
export const REVIEW = "Ready for review";

/** One name per state in Tasks, on the Board and in the bell (`shown_label` in notices.rs). */
export const ATTENTION_LABEL: Record<Attention, string> = {
  approval: "Waiting for approval",
  question: "Question",
  stop: "Stop requested",
  brief: "Waiting for input",
  asked: "Needs you",
  review: REVIEW,
  failed: "Failed",
  exited: "Worker ended",
  stopped: "Stopped",
  quiet: "Quiet",
};

/** The person has to act: a request, or a failure that waits to be continued. */
export function needsYou(task: Pick<TaskItem, "status" | "attention">) {
  if (task.status === "done" || task.status === "canceled") return false;
  return task.attention === "failed" || task.status === "needs_you";
}

/** One count for Tasks, the Board and the bell: a decision and a failure are two numbers. */
export function countNeeds(tasks: readonly Pick<TaskItem, "attention">[]) {
  const failed = tasks.filter((task) => task.attention === "failed").length;
  return { needsYou: tasks.length - failed, failed };
}

/** `4`, `4 · 1 failed` or `1 failed`. */
export const needsText = (tasks: readonly Pick<TaskItem, "attention">[]) => {
  const { needsYou, failed } = countNeeds(tasks);
  if (!failed) return `${needsYou}`;
  return needsYou ? `${needsYou} · ${failed} failed` : `${failed} failed`;
};

/** Tyller itself changed the task last, also under its earlier name. */
export function byHost(task: TaskItem) {
  return task.setBy === "tyller" || task.setBy === "terax";
}

export function awaitingReview(task: TaskItem) {
  return byHost(task) && task.note === "Reported, coordinator checks it";
}

/** The note of a task. A part is checked by the worker that split it off. */
export function noteOf(task: TaskItem) {
  return task.reportsTo && awaitingReview(task) ? `Reported, ${task.reportsTo} checks it` : task.note;
}

/** Work that a restart stopped. The Coordinator goes on with it, or its host asks the owner. */
function goesOn(task: TaskItem) {
  return task.setBy === "tyller" &&
    task.note === "Tyller restarted and this work stopped. The Coordinator checks what is done and goes on.";
}

export function waitingLabel(task?: TaskItem, run?: Run, result?: string) {
  if (task?.attention && task.status !== "done" && task.status !== "canceled")
    return ATTENTION_LABEL[task.attention] ?? ATTENTION_LABEL.asked;
  if (task?.status !== "waiting" || task.reason || task.snoozedUntil) return;
  if (awaitingReview(task)) return REVIEW;
  if (goesOn(task)) return;
  if (run && !run.complete && !DONE_STATES.has(run.status)) return;
  const state = run?.status ?? result;
  if (state === "failed") return "Failed";
  if (state === "stopped") return "Stopped";
  if (state === "done" || state === "complete" || run?.complete) return REVIEW;
  return byHost(task) ? "Needs check" : "Waiting";
}

/** The badge of a task whose worker is done. Only its own status makes it Done. */
export function finishedLabel(task?: TaskItem) {
  return task ? statusLabel(task.status) : "Finished";
}

/** What became of the worker, for its own line. */
export function workerOutcome(run?: Run, result?: string) {
  const state = run?.status ?? result;
  if (state === "failed" || state === "stopped" || state === "ended") return state;
  return state === "done" || state === "complete" || run?.complete ? "finished" : undefined;
}
