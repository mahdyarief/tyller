import { createMemo, For, Show } from "solid-js";
import { agentName } from "./AgentSelect";
import type { TaskItemRowProps } from "./TaskItemRow";
import {
  conversationLabel,
  formatTaskTime,
  priorAttempts,
  type TaskRowData,
} from "./TaskRowModel";
import { OpenFileButton } from "./WorkerHandoff";
import type { Run } from "./WorkerPanel";

type Props = Pick<TaskItemRowProps, "session" | "task" | "opened" | "now"> & {
  current?: Run | TaskRowData;
  note?: string;
};

export function AttemptContext(props: Props) {
  const session = props.session;
  const now = () =>
    typeof props.now === "function" ? props.now() : (props.now ?? Date.now());
  // The row already names the provider and shows elapsed or finished time.
  const summary = () => {
    const item = props.current;
    if (!item) return "";
    const parts = [conversationLabel(item.conversation)];
    const id = "runId" in item ? item.runId : item.id;
    if (props.task.runs?.at(-1) !== id) parts.unshift("Last available");
    if ("runId" in item && item.updatedAt !== undefined)
      parts.push(`Updated ${formatTaskTime(item.updatedAt, now(), false)}`);
    if (!props.opened && item.report && !props.note?.includes(item.report))
      parts.push(`Report: ${item.report}`);
    return parts.filter(Boolean).join(" · ");
  };
  const history = createMemo(() => {
    const item = props.current;
    if (!props.opened || !item) return [];
    return priorAttempts(
      props.task.runs ?? [],
      "runId" in item ? item.runId : item.id,
      session.runs(),
      session.catalog()?.finished ?? [],
    );
  });
  return (
    <>
      <Show when={summary()}>
        {(line) => <p class="ml-9 min-w-0 truncate text-koma-dim">{line()}</p>}
      </Show>
      <Show when={history().length}>
        <section class="ml-9 min-w-0" aria-label="Previous attempts">
          <strong>Previous attempts</strong>
          <For each={history()} keyed={(item) => item.id}>
            {(item) => (
              <div class="min-w-0 break-words py-1">
                <p class="text-koma-dim">
                  {[
                    item().tabName,
                    item().provider && agentName(item().provider ?? ""),
                    conversationLabel(item().conversation),
                    item().state,
                    formatTaskTime(
                      item().endedAt ?? item().updatedAt,
                      now(),
                      false,
                    ),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </p>
                <Show when={item().report}>
                  {(report) => <p class="whitespace-pre-wrap">{report()}</p>}
                </Show>
                <Show when={item().artifact}>
                  {(path) => (
                    <div class="flex min-w-0 flex-wrap items-center gap-2">
                      <code class="min-w-0 break-all">{path()}</code>
                      <Show when={session.onOpenFile}>
                        <OpenFileButton
                          scope={session.scope}
                          runId={item().id}
                          revision={item().revision ?? 0}
                          path={path()}
                          disabled={session.busy()}
                          send={session.send}
                          onOpen={session.onOpenFile}
                        />
                      </Show>
                    </div>
                  )}
                </Show>
              </div>
            )}
          </For>
        </section>
      </Show>
    </>
  );
}
