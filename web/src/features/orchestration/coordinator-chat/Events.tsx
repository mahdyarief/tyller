import type { ChatAgent_Serialize as Agent } from "@/core/bindings";
import { MenuActions } from "@/ui/menu-items";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { MoreMenu } from "../MoreMenu";
import { startReason } from "../StartWait";
import { type Step, TaskLines } from "../TaskLines";
import { TaskPill, workerLabel } from "../TaskPill";
import { reviewNote } from "../taskReviews";
import type {
  FinishedTask,
  Run,
  TaskItem,
  WorkerSession,
} from "../WorkerPanel";
import { finishedLabel, waitingLabel } from "../waitingLabel";
import { quietWorker, workerStatus } from "../workerStatus";
import { ChatMarkdown } from "./ChatMarkdown";
import type { HistoryEntry } from "./history";

function duration(start: number, end: number) {
  const minutes = Math.floor((end - start) / 60_000);
  return minutes < 1 ? "<1 min" : minutes + " min";
}

function taskStatus(
  task?: TaskItem,
  run?: Run,
  finished?: FinishedTask,
  reported?: string,
) {
  if (task?.reason === "approval") return "approval";
  if (
    task?.reason === "question" ||
    (run && workerStatus(run, task ? [task] : []) === "question")
  )
    return "question";
  if (run?.status === "failed" || finished?.state === "failed") return "failed";
  if (task?.status === "done" || task?.status === "canceled")
    return task.status;
  if (run?.complete || (run?.status === "reported" && reported === "done"))
    return "done";
  if (run?.status === "reported" && reported === "progress") return "progress";
  return (
    (run && workerStatus(run, task ? [task] : [])) ??
    finished?.state ??
    reported ??
    task?.status
  );
}

export type ReviewProps = {
  review?: import("@/core/bindings").FollowReview;
};
const [tick, setTick] = createSignal(Date.now());
let subscribers = 0;
let timer: ReturnType<typeof setInterval>;
function watchClock(live: boolean) {
  if (!live) return;
  if (++subscribers === 1) {
    setTick(Date.now());
    timer = setInterval(() => setTick(Date.now()), 10_000);
  }
  return () => {
    if (--subscribers === 0) clearInterval(timer);
  };
}

export function TaskCard(
  props: ReviewProps & {
    visible?: boolean;
    compose?: () => void;
    agents?: Agent[];
    row: HistoryEntry;
    session?: WorkerSession;
  },
) {
  const current = createMemo(() => {
    const row = props.row;
    const catalog = props.session?.catalog();
    const task = catalog?.tasks?.find((t) => String(t.id) === row.worker?.task);
    const id = task?.runs?.at(-1) ?? row.worker?.run;
    const run = id
      ? props.session?.runs().find((r) => r.runId === id)
      : undefined;
    const finished = id
      ? catalog?.finished?.find((r) => r.taskId === id)
      : undefined;
    const same = id === row.worker?.run;
    const end = catalog?.ended?.find((e) => e.runId === id);
    let status = taskStatus(task, run, finished, same ? row.status : undefined);
    const report =
      run?.report || finished?.report || (same ? row.report : undefined);
    if (end?.by === "person" || end?.by === "coordinator") status = "stopped";
    else if (
      ((end && !end.reported) || (same && row.exited && !report)) &&
      status !== "failed"
    )
      status = "ended";
    const waiting = waitingLabel(task, run, finished?.state);
    const provider = run?.provider ?? finished?.provider;
    return {
      task,
      run,
      finished,
      report,
      result: task?.status === "done" ? task.note?.trim() : undefined,
      live: !waiting && ["running", "starting", "progress"].includes(status ?? ""),
      attention: status === "manual" || status === "waiting_paste",
      retry: status === "failed" || status === "ended",
      tab: run?.tabId,
      id,
      title:
        task?.title ||
        run?.title ||
        finished?.title ||
        row.title ||
        "Worker task",
      provider: props.agents?.find((a) => a.id === provider)?.label ?? provider,
      status: waiting ?? (status === "done" ? finishedLabel(task) : workerLabel(status)),
      closed: !!end || !!finished || (same && row.exited),
    };
  });
  const live = () => props.visible !== false && current().live;
  createEffect(live, watchClock);
  const now = () => live() ? Math.max(tick(), Date.now()) : Date.now();
  const quiet = () =>
    current().live && quietWorker(current().run, current().task);
  const elapsed = () => {
    const { run, finished, live } = current();
    const start = run?.startedAt ?? finished?.startedAt;
    const end = live ? now() : (finished?.endedAt ?? run?.updatedAt);
    return start != null && end != null ? duration(start, end) : "";
  };
  const meta = () => {
    const { provider, closed, tab, task } = current();
    return [provider, elapsed(), closed && tab == null && "Terminal closed", task && `Task #${task.id}`]
      .filter(Boolean).join(" · ");
  };
  const reason = () => {
    const { task, run, attention, status, report } = current();
    if (quiet())
      return `No terminal output for ${duration(run?.quietSince ?? now(), now())}. Check the terminal for a prompt.`;
    if (attention)
      return ["Needs attention in the terminal.", startReason(run, task)].filter(Boolean).join(" ");
    if (props.review && task?.status !== "done" && task?.status !== "canceled") return reviewNote(props.review);
    return status === "Ended" && !report ? "Worker exited without a report." : undefined;
  };
  /** The first is the card's one action, the rest are in More. */
  const steps = createMemo((): Step[] => {
    const { task, tab, retry } = current();
    const open = props.session?.props.openChatTask;
    const openTab = tab != null && { label: "Open tab", run: () => props.session?.focus(tab) };
    const first = quiet() || current().attention;
    return [
      first && openTab,
      open && task && { label: "Open task", run: () => open(task.id) },
      retry && props.compose && { label: "Ask Coordinator again", run: props.compose },
      !first && openTab,
    ].filter((step) => !!step);
  });
  return (
    <section class="agents-task-card min-w-0 rounded-xl border border-koma-border bg-koma-panel px-3.5 py-3 shadow-md">
      <div class="flex min-w-0 items-start gap-2">
        <strong class="min-w-0 flex-1 text-[13.5px]">{current().title}</strong>
        <span role="status" data-task-status={current().task?.status}>
          <TaskPill label={quiet() ? "Needs check" : current().status} />
        </span>
        <Show when={steps().length > 1}>
          <MoreMenu title={current().title}>
            {() => <MenuActions actions={() => steps().slice(1).map(({ label, run }) => ({ label, select: run }))} />}
          </MoreMenu>
        </Show>
      </div>
      <Show when={meta() || reason() || steps().length}>
        <TaskLines meta={<span class="truncate" title={meta()}>{meta()}</span>} reason={reason()} full
          tone={quiet() || current().attention ? "attention" : "plain"} live step={steps()[0]} />
      </Show>
      <Show when={props.row.asked}>
        {(text) => <p class="whitespace-pre-wrap [overflow-wrap:anywhere]"><span class="text-koma-dim">You: </span>{text()}</p>}
      </Show>
      <Show when={current().result}>
        {(result) => (
          <div data-task-result="">
            <strong>Result</strong>
            <p class="whitespace-pre-wrap [overflow-wrap:anywhere]">{result()}</p>
          </div>
        )}
      </Show>
      <Show when={current().report}>
        {(report) => (
          <>
            <strong>Worker report</strong>
            <ChatMarkdown report text={report()} />
          </>
        )}
      </Show>
    </section>
  );
}
