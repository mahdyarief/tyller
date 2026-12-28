import { DONE_STATES } from "./TaskRowModel";
import type { Run, TaskItem } from "./WorkerPanel";

export function awaitingReview(task: TaskItem) {
  return (task.setBy === "tyller" || task.setBy === "terax") &&
    task.note === "Reported, coordinator checks it";
}

export function waitingLabel(task?: TaskItem, run?: Run, result?: string) {
  if (task?.status !== "waiting" || task.reason) return;
  if (awaitingReview(task)) return "Done";
  if (run && !run.complete && !DONE_STATES.has(run.status)) return;
  const state = run?.status ?? result;
  if (state === "failed") return "Failed";
  if (state === "stopped") return "Stopped";
  if (state === "done" || state === "complete" || run?.complete) return "Done";
  if (task.setBy === "tyller" || task.setBy === "terax") {
    return "Needs check";
  }
  return "Waiting";
}
