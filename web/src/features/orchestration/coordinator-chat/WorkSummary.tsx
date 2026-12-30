import type { WakeStatus_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { createMemo, For, Show } from "solid-js";
import { activeWait, openTask } from "../taskChecks";
import type { WorkerSession } from "../WorkerPanel";
import { sessionKey, type TaskItem } from "../workerSessionModel";

function remaining(task: TaskItem) {
  const decision = task.decision as
    | (TaskItem["decision"] & { questions?: { answer?: unknown }[] })
    | undefined;
  if (task.status !== "needs_you" || !decision || decision.answer) return 0;
  return decision.questions?.filter((q) => !q.answer).length ?? 1;
}

function count(value: number, word: string) {
  return `${value} ${word}${value === 1 ? "" : "s"}`;
}

/** This Space's work outlives the current conversation and engine. */
export function WorkSummary(props: {
  session?: WorkerSession;
  wake?: WakeStatus_Serialize;
}) {
  const current = () => {
    const s = props.session;
    if (s?.props && s.key === sessionKey(s.props)) return s;
  };
  const rows = createMemo(() => {
    const tasks = current()?.catalog?.()?.tasks ?? [];
    const waits = props.wake?.waits?.filter(activeWait) ?? [];
    return tasks
      .filter(openTask)
      .map((task) => ({
        task,
        decisions: remaining(task),
        waits: waits.filter((w) => w.task === task.id).length,
      }))
      .sort((a, b) => b.decisions - a.decisions || b.waits - a.waits);
  });
  const summary = () => {
    const decisions = rows().reduce((n, r) => n + r.decisions, 0);
    const waits = rows().reduce((n, r) => n + r.waits, 0);
    return [
      `${rows().length} open`,
      count(decisions, "decision"),
      count(waits, "wait"),
    ].join(" · ");
  };
  return (
    <Show when={rows().length}>
      <Disclosure
        class="mx-auto w-full min-w-0 max-w-3xl text-xs text-koma-dim"
        summaryClass="min-h-7 pointer-coarse:min-h-11"
        summaryLabel={`Space work: ${summary()}`}
        summary={
          <span class="block truncate tabular-nums text-koma-fg">
            {summary()}
          </span>
        }
      >
        <ul class="max-h-40 min-w-0 overflow-y-auto">
          <For each={rows()} keyed={(row) => row.task.id}>
            {(row) => {
              const label = () => `#${row().task.id} ${row().task.title}`;
              const detail = () =>
                [
                  row().decisions && count(row().decisions, "decision"),
                  row().waits && count(row().waits, "automatic wait"),
                ]
                  .filter(Boolean)
                  .join(" · ");
              return (
                <li class="flex min-w-0 flex-wrap items-center gap-x-1">
                  <Show
                    when={current()?.props.openChatTask}
                    fallback={<span class="min-w-0 truncate">{label()}</span>}
                  >
                    <Button
                      variant="ghost"
                      size="sm"
                      class="min-w-0 shrink justify-start px-1 pointer-coarse:min-h-11"
                      title={label()}
                      onClick={() =>
                        current()?.props.openChatTask?.(row().task.id)
                      }
                    >
                      <span class="truncate text-koma-fg">{label()}</span>
                    </Button>
                  </Show>
                  <Show when={detail()}>
                    <span>{detail()}</span>
                  </Show>
                </li>
              );
            }}
          </For>
        </ul>
      </Disclosure>
    </Show>
  );
}
