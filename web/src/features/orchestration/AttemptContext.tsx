import type { WorkerAsk } from "@/core/bindings";
import { For, Show } from "solid-js";
import { agentName } from "./AgentSelect";
import { ClampedText } from "./ClampedText";
import type { TaskItemRowProps } from "./TaskItemRow";
import {
  conversationLabel,
  formatTaskTime,
  type taskAttempts,
} from "./TaskRowModel";
import { askNote } from "./taskReviews";
import { OpenFileButton } from "./WorkerHandoff";

type Props = Pick<TaskItemRowProps, "session" | "opened" | "now"> & {
  attempts: ReturnType<typeof taskAttempts>;
  note?: string;
  asked?: WorkerAsk;
  decision?: TaskItemRowProps["task"]["decision"];
};

export function AttemptContext(props: Props) {
  const session = props.session;
  const now = () =>
    typeof props.now === "function" ? props.now() : (props.now ?? Date.now());
  // The row already names the provider and shows elapsed or finished time.
  const summary = () => {
    const { current, history } = props.attempts;
    const item = current ?? (!props.opened && history[0]);
    if (!item) return "";
    const parts = props.opened ? [conversationLabel(item.conversation)] : [];
    if (item.retryOf) parts.unshift("Retry");
    if (!current) parts.unshift("Last available");
    if (props.opened && item.run && item.updatedAt !== undefined)
      parts.push(`Updated ${formatTaskTime(item.updatedAt, now(), false)}`);
    if (!props.opened && item.report && !props.note?.includes(item.report))
      parts.push(`Report: ${item.report}`);
    return parts.filter(Boolean).join(" · ");
  };
  const asked = () => {
    const ask = props.asked;
    return ask && askNote(ask, session.runs()?.find((run) => run.runId === ask.run), now());
  };
  const history = () => props.opened ? props.attempts.history : [];
  return (
    <>
      <Show when={asked()}>
        {(line) => <p data-worker-ask class="min-w-0 break-words text-koma-dim">{line()}</p>}
      </Show>
      <Show when={summary()}>
        {(line) => <p class={props.opened ? "min-w-0 break-words text-koma-dim" : "min-w-0 truncate text-koma-dim"}>{line()}</p>}
      </Show>
      <Show when={props.opened && props.decision?.answer ? props.decision : undefined}>
        {(asked) => <p class="min-w-0 break-words text-koma-dim">{asked().question} Your answer: {asked().answer}</p>}
      </Show>
      <Show when={history().length}>
        <section class="min-w-0" aria-label="Previous attempts">
          <strong>Previous attempts</strong>
          <For each={history()} keyed={(item) => item.id}>
            {(item) => (
              <div class="min-w-0 break-words py-1">
                <p class="text-koma-dim">
                  {[
                    item().retryOf && "Retry",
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
                  {(report) => <ClampedText text={report()} />}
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
