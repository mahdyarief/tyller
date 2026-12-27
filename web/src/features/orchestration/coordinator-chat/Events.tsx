import type { ChatAgent_Serialize as Agent } from "@/core/bindings";
import { createMemo, Show } from "solid-js";
import { Button } from "@/ui/button";
import type {
  FinishedTask,
  Run,
  TaskItem,
  WorkerSession,
} from "../WorkerPanel";
import type { HistoryEntry } from "./history";

const states: Record<string, string> = {
  planned: "Planned",
  approval: "Waiting for approval",
  in_progress: "Running",
  progress: "Running",
  running: "Running",
  question: "Needs answer",
  manual: "Waiting for input",
  waiting_paste: "Waiting for input",
  reported: "Reported",
  needs_you: "Needs you",
  waiting: "Waiting",
  done: "Finished",
  complete: "Finished",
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
  if (task?.reason === "question" || run?.status === "question")
    return "question";
  if (run?.status === "failed" || finished?.state === "failed") return "failed";
  if (task?.status === "done" || task?.status === "canceled")
    return task.status;
  if (run?.complete || (run?.status === "reported" && reported === "done"))
    return "done";
  return run?.status ?? finished?.state ?? reported ?? task?.status;
}

export function TaskCard(props: {
  agents?: Agent[];
  row: HistoryEntry;
  session?: WorkerSession;
}) {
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
    const status = taskStatus(
      task,
      run,
      finished,
      same ? row.status : undefined,
    );
    const provider = run?.provider ?? finished?.provider;
    return {
      task,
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
      report:
        run?.report || finished?.report || (same ? row.report : undefined),
      closed: !!finished || (same && row.exited),
    };
  });
  return (
    <section class="my-2 flex min-w-0 flex-col gap-1 rounded-md border border-koma-border p-3">
      <strong>{current().title}</strong>
      <p class="text-koma-dim">
        {[current().provider, current().status].filter(Boolean).join(" · ")}
      </p>
      <Show when={current().status === "Running" && current().tab != null && !current().report}>
        <p class="text-koma-dim">If progress stalls, open the terminal to check for a folder trust prompt.</p>
      </Show>
      <Show when={current().report}>
        {(report) => (
          <>
            <strong>Worker report</strong>
            <p class="whitespace-pre-wrap">{report()}</p>
          </>
        )}
      </Show>
      <div class="flex flex-wrap items-center gap-2">
        <Show
          when={props.session?.props.openChatTask && current().task?.id}
          keyed
        >
          {(id) => (
            <Button
              size="sm"
              variant="outline"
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
              variant="outline"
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
