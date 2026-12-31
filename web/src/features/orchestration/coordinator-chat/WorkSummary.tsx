import type { WakeStatus_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { createMemo, For, Show } from "solid-js";
import { activeWait, openTask } from "../taskChecks";
import type { WorkerSession } from "../WorkerPanel";
import { sessionKey, type TaskItem } from "../workerSessionModel";

function remaining(task: TaskItem) {
  const decision = task.decision;
  if (task.status !== "needs_you" || !decision || decision.answer) return 0;
  return decision.questions?.filter((q) => !q.answer).length ?? 1;
}

function count(value: number, word: string) {
  return value && `${value} ${word}${value === 1 ? "" : "s"}`;
}

/** This Space's work outlives the current conversation and engine. */
export function WorkSummary(props: {
  session?: WorkerSession;
  wake?: WakeStatus_Serialize;
  /** The log already shows the decision of this task. */
  decided?: (task: number) => boolean;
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
        decisions: props.decided?.(task.id) ? 0 : remaining(task),
        waits: waits.filter((w) => w.task === task.id).length,
      }))
      .filter((r) => r.waits || !props.decided?.(r.task.id))
      .sort((a, b) => b.decisions - a.decisions || b.waits - a.waits);
  });
  const total = (key: "decisions" | "waits") =>
    rows().reduce((n, r) => n + r[key], 0);
  const rest = () =>
    [rows().length, count(total("waits"), "wait")].filter(Boolean).join(" · ");
  const Row = (p: { row: ReturnType<typeof rows>[number] }) => {
    const label = () => `#${p.row.task.id} ${p.row.task.title}`;
    const text = (action?: boolean) => (
      <>
        <strong>
          <span>#{p.row.task.id}</span> {p.row.task.title}
        </strong>{" "}
        <Show
          when={p.row.decisions}
          fallback={
            <span>
              {[count(p.row.waits, "wait"), action && "Open task"]
                .filter(Boolean)
                .join(" · ")}
            </span>
          }
        >
          <span class="task-pill" data-label="Needs you">
            {action ? "Review decision" : "Needs you"}
          </span>
        </Show>
      </>
    );
    return (
      <Show
        when={current()?.props.openChatTask}
        fallback={
          <div class="work-row" title={label()}>
            {text()}
          </div>
        }
      >
        <Button
          variant="ghost"
          size="sm"
          class="work-row"
          title={label()}
          onClick={() => current()?.props.openChatTask?.(p.row.task.id)}
        >
          {text(true)}
        </Button>
      </Show>
    );
  };
  return (
    <Show when={rows().length}>
      <section
        aria-label="Space work"
        class="space-work"
      >
        <Show when={rows().length > 1} fallback={<Row row={rows()[0]} />}>
          <Disclosure
            summary={
              <span class="work-row">
                <strong>
                  Open work <span>{rest()}</span>
                </strong>{" "}
                <Show when={count(total("decisions"), "decision")}>
                  {(text) => (
                    <span class="task-pill" data-label="Needs you">
                      {text()}
                    </span>
                  )}
                </Show>
              </span>
            }
          >
            <ul>
              <For each={rows()} keyed={(row) => row.task.id}>
                {(row) => (
                  <li>
                    <Row row={row()} />
                  </li>
                )}
              </For>
            </ul>
          </Disclosure>
        </Show>
      </section>
    </Show>
  );
}
