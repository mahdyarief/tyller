import { formatTaskTime, type taskAttempts } from "./TaskRowModel";
import type { TaskItem } from "./WorkerPanel";

/** How a closed task ended, and when. Its note may be older than that. */
export function taskEnded(task: TaskItem, now: number) {
  const { status, setBy, checked, decision, updatedAt } = task;
  if (status !== "done" && status !== "canceled") return "";
  const by = setBy === "person" ? "you" : setBy === "agent" && "the Coordinator";
  let how = by && `${status === "done" ? "Closed" : "Canceled"} by ${by}`;
  if (status === "done" && checked) how = "Checked by Coordinator";
  else if (status === "done" && decision?.closed) how = "Confirmed by you";
  return how && [how, formatTaskTime(updatedAt, now, false)].filter(Boolean).join(" · ");
}

/** The newest report, unless the card already says it. An earlier attempt counts once nobody works and the last one left nothing. */
export function taskResult(
  { current, history }: ReturnType<typeof taskAttempts>,
  live: boolean,
  said: readonly (string | undefined)[],
) {
  const repeats = !!current?.report && said.some((text) => text?.includes(current.report!));
  const report = repeats ? undefined : current?.report;
  if (current && (report || current.artifact)) {
    const done = current.state === "done" || current.state === "complete" || current.complete;
    let label = done ? "Result" : "Last report";
    if (live) label = "Latest report";
    return { item: current, report, label, at: live ? current.updatedAt : undefined };
  }
  const item = repeats || live ? undefined : history.find((past) => past.report || past.artifact);
  return item && { item, report: item.report, label: `From an earlier attempt · ${item.tabName}`, at: item.endedAt ?? item.updatedAt };
}
