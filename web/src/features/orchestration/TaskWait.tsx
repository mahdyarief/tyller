import type { ReminderStatus } from "@/core/bindings";
import { stateName } from "@/features/github/lib/words";
import { Button } from "@/ui/button";
import { Popover } from "@/ui/popover";
import { For, Show } from "solid-js";
import type { FollowUps } from "./coordinator-chat/FollowUps";
import { reminderTime } from "./coordinator-chat/Reminders";
import { runTask, taskAttempts } from "./TaskRowModel";
import { readLink } from "./taskLinks";
import type { TaskItem, WorkerSession } from "./WorkerPanel";

type Wake = Parameters<typeof FollowUps>[0]["wake"];

/** What ends the wait, or that nothing in Tyller does. */
function end(task: TaskItem, wake: Wake, reminder?: ReminderStatus) {
  const asked = wake?.follow?.asked.find((ask) => ask.task === task.id);
  if (asked?.state === "sent" || asked?.state === "read") return "Waits for an answer from its worker.";
  const review = wake?.follow?.pending.find((item) => item.task === task.id);
  if (review?.reviewing) return "The Coordinator checks the report now.";
  if (review?.waiting) return "The Coordinator checks the report next.";
  if (review) return `The report waits for you. ${review.reason ?? ""}`.trim();
  if (reminder?.told) return "Check it by hand now.";
  if (reminder?.checkBack) return `Nothing reports this to Tyller. It asks you to check ${reminderTime(reminder.due)}.`;
  if (reminder) return `Tyller reminds you ${reminderTime(reminder.due)}.`;
  return "Nothing reports this to Tyller. Check it by hand.";
}

/** Who had the task last. A missing record never reads as finished. */
function holder(task: TaskItem, session?: WorkerSession) {
  if (!task.runs?.length) return "No worker.";
  const id = task.runs.at(-1);
  const run = session?.runs?.().find((item) => item.runId === id);
  if (run && !run.complete) return `${runTask(run).tabName || "Its worker"} still has it.`;
  const last = taskAttempts(task.runs, session?.runs?.() ?? [], session?.catalog?.()?.finished ?? [], false).current;
  return last ? `Last worker: ${last.tabName || "no name"}, ${last.state}.` : "Last worker unknown.";
}

function pull(task: TaskItem, wake: Wake) {
  const links = task.links?.filter((text) => readLink(text).kind === "pull") ?? [];
  const link = links.at(-1);
  if (!link) return "";
  const seen = wake?.pulls?.find((item) => item.task === task.id && item.link === link);
  const more = links.length > 1 ? ` The newest of ${links.length}.` : "";
  return `Pull request ${readLink(link).label}: ${seen ? `${stateName[seen.state].toLowerCase()} when last read` : "not read yet"}.${more}`;
}

/** The waiting tasks: for what, who had them and what comes next. It only informs. */
export function TaskWait(props: { session?: WorkerSession; wake?: Wake }) {
  const rows = () => (props.session?.catalog?.()?.tasks ?? []).filter((task) => task.status === "waiting");
  const reminder = (id: number) => props.wake?.reminders?.find((item) => item.task === id);
  return (
    <Show when={rows().length}>
      <div class="mx-auto w-full max-w-3xl shrink-0">
        <Popover side="top" label="Waiting tasks" class="w-80 max-w-[calc(100vw-2rem)] p-2 text-xs"
          trigger={({ id, open, toggle }) => (
            <Button variant="outline" aria-haspopup="dialog" aria-expanded={open() ? "true" : "false"}
              aria-controls={open() ? id : undefined} class="bg-card px-3 shadow-sm pointer-coarse:h-11" onClick={toggle}>
              {rows().length === 1 ? "1 waiting task" : `${rows().length} waiting tasks`}
            </Button>
          )}>
          {() => (
            <ul class="flex flex-col gap-2">
              <For each={rows()} keyed={(task) => task.id}>
                {(task) => (
                  <li class="min-w-0 [overflow-wrap:anywhere]">
                    <strong>#{task().id} {task().title}</strong>
                    <Show when={task().note}>{(note) => <p>{note()}</p>}</Show>
                    <p class="text-koma-dim">
                      {[end(task(), props.wake, reminder(task().id)), holder(task(), props.session), pull(task(), props.wake)]
                        .filter(Boolean).join(" ")}
                    </p>
                  </li>
                )}
              </For>
            </ul>
          )}
        </Popover>
      </div>
    </Show>
  );
}
