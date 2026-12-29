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

/** A tab can serve several tasks. The most recent assignment owns its live label. */
export function workerBoard(result: import("./WorkerPanel").WorkerResult) {
  const byRun = new Map<string, TaskItem>();
  for (const task of result.tasks ?? []) {
    for (const id of task.runs ?? []) {
      const previous = byRun.get(id);
      if (!previous || task.id > previous.id) byRun.set(id, task);
    }
  }
  const ended = new Set(result.ended?.map(end => end.tabId));
  const coordinator = result.coordinatorState;
  if (coordinator?.state === "ended" && coordinator.tabId != null) ended.add(coordinator.tabId);
  const tabs = new Map<number, Run>();
  for (const run of result.runs ?? []) {
    if (run.tabId == null || ended.has(run.tabId)) continue;
    const previous = tabs.get(run.tabId);
    if (!previous || (run.updatedAt ?? 0) >= (previous.updatedAt ?? 0)) tabs.set(run.tabId, run);
  }
  return {
    coordinator: coordinator?.state === "running" ? coordinator : undefined,
    ended,
    children: Array.from(tabs.values(), run => {
      const task = byRun.get(run.runId);
      return {
        tabId: run.tabId, tabName: run.tabName, provider: run.provider,
        title: task ? task.title.trim() || `Task ${task.id}` : run.title?.trim() || run.tabName,
        taskStatus: task?.status, status: workerStatus(run, result.tasks),
        updatedAt: task?.updatedAt ?? run.updatedAt,
      };
    }),
  };
}

export function quietWorker(run?: Run, task?: TaskItem) {
  if (task && (task.reason || task.snoozedUntil || task.status === "done" || task.status === "canceled"))
    return false;
  return run?.status === "running" && !run.complete && (!run.wait || run.wait.reason === "clear") && run.quietSince != null;
}
