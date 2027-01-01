import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { Select } from "@/ui/select";
import { createMemo, createSignal, For, Show, untrack } from "solid-js";
import type { CheckActions } from "./checkActions";
import { reminderTime } from "./coordinator-chat/Reminders";
import { type CheckTask, openTask, type WaitStatus } from "./taskChecks";
import { readLink } from "./taskLinkModel";

const outcomes: Record<WaitStatus["state"], string> = {
  waiting: "Waiting",
  retrying: "Read failed",
  event: "Task changed",
  elapsed: "Deadline reached",
  checked: "PR read",
  failed: "Check failed",
  cancelled: "Cancelled",
};
function retryTime(item: WaitStatus) {
  return item.next ? reminderTime(item.next) : "pending";
}

function subject(item: WaitStatus) {
  const label = item.link && readLink(item.link).label;
  if (item.trigger === "pull")
    return `Task #${item.task} · PR ${label || "check"}`;
  return `Task #${item.task} · Task change`;
}

export function WaitList(props: { actions: CheckActions }) {
  const a = props.actions;
  return (
    <>
      <Show when={a.active().length}>
        <section
          aria-label="Active waits"
          class="flex flex-col gap-2 border-t border-koma-border pt-3"
        >
          <h3 class="font-semibold">Active waits</h3>
          <For each={a.active()} keyed={(w) => w.request}>
            {(w) => (
              <div class="flex flex-wrap items-center gap-2">
                <div class="min-w-0 grow basis-44">
                  <p>{subject(w())}</p>
                  <p class="tabular-nums text-koma-dim">
                    Due {reminderTime(w().due)}
                  </p>
                  <Show when={w().state === "retrying"}>
                    <p>Read failed · retry {retryTime(w())}</p>
                  </Show>
                </div>
                <Show when={a.mayWait()}>
                  <Button
                    variant="ghost"
                    size="sm"
                    class="pointer-coarse:my-2"
                    aria-label={`Cancel wait for ${subject(w())} due ${reminderTime(w().due)}`}
                    disabled={a.cancelling(w())}
                    onClick={() => a.cancel(w())}
                  >
                    Cancel
                  </Button>
                </Show>
              </div>
            )}
          </For>
        </section>
      </Show>
      <Show when={a.finished().length}>
        <Disclosure
          class="border-t border-koma-border pt-3"
          summary={`Recent results (${a.finished().length})`}
          summaryClass="font-medium pointer-coarse:min-h-11"
        >
          <ul class="mt-2 flex flex-col gap-2">
            <For each={a.finished()} keyed={(w) => w.request}>
              {(w) => (
                <li>
                  {subject(w())} · {outcomes[w().state]}
                  <Show when={w().at}>
                    {(at) => (
                      <span class="tabular-nums text-koma-dim">
                        {" "}
                        · {reminderTime(at())}
                      </span>
                    )}
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Disclosure>
      </Show>
    </>
  );
}

export const durations = [
  { value: 900, label: "15 minutes" },
  { value: 3600, label: "1 hour" },
  { value: 86400, label: "24 hours" },
];

export function WaitSetup(props: {
  actions: CheckActions;
  tasks: readonly CheckTask[];
}) {
  const a = props.actions;
  const options = createMemo(() =>
    props.tasks.filter(openTask).map((task) => ({
      value: task.id,
      label: `#${task.id} ${task.title ?? ""}`.trim(),
    })),
  );
  // A snapshot can reorder or remove tasks while the picker is open.
  const [selected, choose] = createSignal(
    untrack(() => (options().length === 1 ? options()[0].value : 0)),
  );
  const task = () =>
    props.tasks.find((t) => t.id === selected() && openTask(t));
  return (
    <Show when={options().length}>
      <div class="flex items-center justify-between gap-2 border-t border-koma-border pt-3">
        <span class="font-semibold">Deadline in</span>
        <Select
          label="Deadline in"
          options={durations}
          value={a.delay()}
          onChange={a.setDelay}
          class="pointer-coarse:my-2"
        />
      </div>
      <Show when={a.mayWait()}>
        <section aria-label="Task change" class="flex flex-col gap-1">
          <h3 class="font-semibold">Task change</h3>
          <p class="text-koma-dim">
            Report the next change or the deadline, whichever comes first.
          </p>
          <div class="flex flex-col items-end gap-2 pointer-coarse:gap-0 sm:flex-row sm:items-center sm:pointer-coarse:gap-2">
            <Select
              label="Task to watch"
              options={
                task()
                  ? options()
                  : [
                      { value: 0, label: "Choose a task", disabled: true },
                      ...options(),
                    ]
              }
              value={task()?.id ?? 0}
              onChange={choose}
              class="w-full min-w-0 shrink pointer-coarse:my-2"
            />
            <Show when={task()}>
              {(current) => (
                <Button
                  variant="outline"
                  size="sm"
                  class="pointer-coarse:my-2"
                  disabled={a.changing(current()) || a.scheduled(current())}
                  onClick={() => a.scheduleChange(task)}
                >
                  {a.scheduled(current())
                    ? "Waiting for change"
                    : "Wait for change"}
                </Button>
              )}
            </Show>
          </div>
        </section>
      </Show>
    </Show>
  );
}
