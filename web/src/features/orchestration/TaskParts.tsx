import { Disclosure } from "@/ui/disclosure";
import { For, Show } from "solid-js";
import { agentName } from "./AgentSelect";
import { currentRunId } from "./TaskRowModel";
import { StatusIcon, statusLabel } from "./TaskStatus";
import type { Run, TaskItem, WorkerResult } from "./WorkerPanel";

type Session = { catalog: () => WorkerResult | undefined; runs: () => Run[] };

const taskParts = (session: Session, task: TaskItem) =>
  (session.catalog()?.tasks ?? []).filter((item) => item.parentTask === task.id);

/** How far the parts are, without the canceled ones. */
function partsLine(parts: readonly TaskItem[]) {
  const kept = parts.filter((part) => part.status !== "canceled");
  const done = kept.filter((part) => part.status === "done").length;
  return kept.length ? `${done}/${kept.length} parts done` : "Parts canceled";
}

/** Says after the line of a card what the task belongs to and how far its parts are. */
export function partsMeta(line: string, session: Session, task: TaskItem, opened?: boolean) {
  const parts = opened ? [] : taskParts(session, task);
  return [
    line,
    task.parentTask !== undefined && `part of #${task.parentTask}`,
    parts.length > 0 && partsLine(parts),
  ].filter(Boolean).join(" · ");
}

/** The tasks that were split off this one, one line each. */
export function TaskParts(props: {
  session: Session;
  task: TaskItem;
  open?: (task: TaskItem) => void;
}) {
  const parts = () => taskParts(props.session, props.task);
  const worker = (part: TaskItem) => {
    const id = currentRunId(
      part.runs,
      props.session.runs(),
      props.session.catalog()?.finished ?? [],
    );
    const run = props.session.runs().find((item) => item.runId === id);
    return run && [run.tabName, run.provider && agentName(run.provider)].filter(Boolean).join(" · ");
  };
  return (
    <Show when={parts().length}>
      <Disclosure open summary={partsLine(parts())}>
        <ul aria-label="Parts" class="m-0 flex min-w-0 list-none flex-col p-0 pl-3.5">
          <For each={parts()} keyed={(part) => part.id}>
            {(part) => (
              <li class="min-w-0">
                <button
                  type="button"
                  class="flex min-h-7 w-full min-w-0 items-center gap-1.5 rounded-md px-1.5 text-left outline-none hover:bg-koma-hover focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default disabled:hover:bg-transparent"
                  disabled={!props.open}
                  onClick={() => props.open?.(part())}
                >
                  <StatusIcon status={part().status} />
                  <span class="sr-only">{statusLabel(part().status)}</span>
                  <span class="min-w-0 flex-1 truncate text-koma-fg/80" title={part().title}>{part().title}</span>
                  <Show when={worker(part())}>
                    {(name) => <span class="max-w-[45%] shrink-0 truncate">{name()}</span>}
                  </Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Disclosure>
    </Show>
  );
}
