import type { ChatAgent_Serialize as Agent } from "@/core/bindings";
import { createMemo, createSignal, createEffect, Show } from "solid-js";
import { Button } from "@/ui/button";
import type {
  FinishedTask,
  Run,
  TaskItem,
  WorkerSession,
} from "../WorkerPanel";
import type { HistoryEntry } from "./history";

import { TaskPill } from "../TaskPill";
import { quietWorker, workerStatus } from "../workerStatus";
import { startReason } from "../StartWait";
import { ChatMarkdown } from "./ChatMarkdown";

function duration(start: number, end: number) {
  const minutes = Math.floor((end - start) / 60_000);
  return minutes < 1 ? "<1 min" : minutes + " min";
}

const states: Record<string, string> = {
  starting: "Starting",
  planned: "Planned",
  approval: "Waiting for approval",
  in_progress: "Running",
  progress: "Running",
  running: "Running",
  question: "Question",
  manual: "Waiting for input",
  waiting_paste: "Waiting for input",
  reported: "Reported",
  needs_you: "Needs you",
  waiting: "Waiting",
  done: "Done",
  complete: "Done",
  failed: "Failed",
  canceled: "Cancelled",
  stopped: "Stopped",
  ended: "Ended",
};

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
  resume?: (review: import("@/core/bindings").FollowReview) => void;
};
export function TaskCard(
  props: ReviewProps & {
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
    const provider = run?.provider ?? finished?.provider;
    return {
      task,
      run,
      finished,
      report,
      live: ["running", "starting", "progress"].includes(status ?? ""),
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
      status:
        status && Object.hasOwn(states, status)
          ? states[status]
          : "Worker update",
      closed: !!end || !!finished || (same && row.exited),
    };
  });
  const [now, setNow] = createSignal(Date.now());
  createEffect(
    () => current().live && current().run?.runId,
    (id) => {
      if (!id) return;
      setNow(Date.now());
      const timer = setInterval(() => setNow(Date.now()), 10_000);
      return () => clearInterval(timer);
    },
  );
  const quiet = () => current().live && quietWorker(current().run, now());
  const elapsed = () => {
    const { run, finished, live } = current();
    const start = run?.startedAt ?? finished?.startedAt;
    const end = live ? now() : finished?.endedAt ?? run?.updatedAt;
    return start != null && end != null ? duration(start, end) : "";
  };
  return (
    <section class="flex min-w-0 flex-col gap-1 rounded-xl border border-koma-border bg-koma-panel px-3.5 py-3 shadow-md">
      <div class="flex flex-wrap items-center gap-2">
        <strong class="min-w-0 flex-1 text-[13.5px]">{current().title}</strong>
        <span role="status" data-task-status={current().task?.status}>
          <TaskPill label={quiet() ? "Needs check" : current().status} />
        </span>
      </div>
      <p class="text-koma-dim empty:hidden">
        {[current().provider, elapsed()].filter(Boolean).join(" · ")}
        <Show when={current().task?.status === "waiting" && current().status === "Done"}>
          {" "}· Task awaiting review
        </Show>
      </p>
      <Show
        when={
          props.review &&
          current().task?.status !== "done" &&
          current().task?.status !== "canceled" &&
          props.review
        }
      >
        {(r) => (
          <Show
            when={r().reviewing}
            fallback={
              <>
                <p>
                  {r().paused
                    ? "Automatic reviews paused. Continue?"
                    : "Report received. Not reviewed yet."}
                </p>
                <Show when={props.resume}>
                  <Button
                    class="self-start"
                    size="sm"
                    onClick={() => props.resume?.(r())}
                  >
                    Continue with Coordinator
                  </Button>
                </Show>
              </>
            }
          >
            <p role="status">Coordinator reviewing…</p>
          </Show>
        )}
      </Show>
      <Show when={current().attention}>
        <p>
          Needs attention in the terminal.{" "}
          {startReason(current().run, current().task)}
        </p>
      </Show>
      <Show when={current().status === "Ended" && !current().report}>
        <p>Worker exited without a report.</p>
      </Show>
      <Show when={current().report}>
        {(report) => (
          <>
            <strong>Worker report</strong>
            <ChatMarkdown report text={report()} />
          </>
        )}
      </Show>
      <div class={`flex flex-wrap items-center gap-1 empty:hidden ${quiet() ? "mt-1 rounded-lg bg-amber-500/10 p-2" : "justify-end"}`}>
        <Show when={quiet()}>
          <span class="min-w-0 flex-[1_1_200px] text-amber-900 dark:text-amber-200">
            No update for {duration(current().run?.updatedAt ?? current().run?.startedAt ?? now(), now())}. Check the terminal for a prompt.
          </span>
        </Show>
        <Show when={current().retry && props.compose}>
          <Button size="sm" variant="ghost" onClick={() => props.compose?.()}>
            Ask Coordinator again
          </Button>
        </Show>
        <Show
          when={props.session?.props.openChatTask && current().task?.id}
          keyed
        >
          {(id) => (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                if (current().task?.id === id)
                  props.session?.props.openChatTask?.(id);
              }}
            >
              Open task
            </Button>
          )}
        </Show>
        <Show
          when={current().tab != null && current().id}
          keyed
          fallback={
            <Show when={current().closed}>
              <span class="text-koma-dim">Terminal closed</span>
            </Show>
          }
        >
          {(id) => (
            <Button
              size="sm"
              variant={quiet() ? "secondary" : "ghost"}
              onClick={() => {
                const live = current();
                if (live.id === id && live.tab != null)
                  props.session?.focus(live.tab);
              }}
            >
              Open terminal
            </Button>
          )}
        </Show>
      </div>
    </section>
  );
}
