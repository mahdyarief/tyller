import type { Run, TaskItem } from "./WorkerPanel";

/** A worker's status beside the task list: as there, a closed task asks nothing any more. */
export function workerStatus(
  run: Pick<Run, "runId" | "status" | "free">,
  tasks?: readonly TaskItem[],
): string {
  if (run.free) return "free";
  const closed = tasks?.some(
    (task) =>
      (task.status === "done" || task.status === "canceled") &&
      task.runs?.includes(run.runId),
  );
  return run.status === "question" && closed ? "reported" : run.status;
}
