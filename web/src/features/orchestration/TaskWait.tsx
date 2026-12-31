import type { ReminderStatus } from "@/core/bindings";
import { Popover } from "@/ui/popover";
import { For, Show } from "solid-js";
import type { FollowUps } from "./coordinator-chat/FollowUps";
import { reminderTime } from "./coordinator-chat/Reminders";
import { StatusCount } from "./coordinator-chat/StatusCount";
import { currentRunId, runTask, taskAttempts } from "./TaskRowModel";
import { activeWait, type Checks, pullRows, pullSummary } from "./taskChecks";
import { reviewNote } from "./taskReviews";
import type { TaskItem, WorkerSession } from "./WorkerPanel";
import { noteOf } from "./waitingLabel";

type Wake =
  | (NonNullable<Parameters<typeof FollowUps>[0]["wake"]> & Checks)
  | undefined;

/** Who checks a wait that nothing in Tyller ends, and when. */
function next(wake: Wake, check: ReminderStatus) {
  if (!check.byCoordinator) return check.told ? "Check it by hand now." : `Tyller asks you to check it ${reminderTime(check.due)}.`;
  const works = wake?.enabled ? !wake.paused || wake.paused.endsWith("limit reached") : wake?.follow?.enabled;
  const what = check.reason ? `: ${check.reason.replace(/\.$/, "")}.` : ".";
  if (check.told) return works ? "The Coordinator checks it now." : "Tyller asks you how to go on.";
  const when = reminderTime(check.due);
  return works ? `The Coordinator checks it ${when}${what}` : `Automatic work is off, so Tyller asks you ${when}${what}`;
}

/** What ends the wait, or that nothing in Tyller does. */
function end(task: TaskItem, wake: Wake, check?: ReminderStatus) {
  const asked = wake?.follow?.asked.find((ask) => ask.task === task.id);
  if (asked && !asked.late && (asked.state === "sent" || asked.state === "read")) return "Waits for an answer from its worker.";
  const review = wake?.follow?.pending.find((item) => item.task === task.id);
  if (review?.reviewing) return "The Coordinator checks the report now.";
  if (review) return reviewNote(review);
  const waits =
    wake?.waits?.filter((item) => item.task === task.id && activeWait(item)) ??
    [];
  const lines = waits.map((item) => {
    const when = reminderTime(item.next ?? item.due);
    if (item.trigger === "taskChanged")
      return `Waiting for a task change or ${when}.`;
    return `Pull request check ${when}.`;
  });
  if (check) lines.push(next(wake, check));
  return lines.join(" ") || "Nothing reports this to Tyller.";
}

/** Who had the task last. A missing record never reads as finished. */
function holder(task: TaskItem, session?: WorkerSession) {
  if (!task.runs?.length) return "No worker.";
  const id = currentRunId(
    task.runs,
    session?.runs?.() ?? [],
    session?.catalog?.()?.finished ?? [],
  );
  const run = session?.runs?.().find((item) => item.runId === id);
  if (run && !run.complete) return `${runTask(run).tabName || "Its worker"} still has it.`;
  const last = taskAttempts(task.runs, session?.runs?.() ?? [], session?.catalog?.()?.finished ?? [], false).current;
  return last ? `Last worker: ${last.tabName || "no name"}, ${last.state}.` : "Last worker unknown.";
}

function pull(task: TaskItem, wake: Wake) {
  return pullRows([task], wake?.pulls ?? [], wake)
    .map(pullSummary)
    .join(" ");
}

/** The waiting tasks: for what, who had them and what comes next. It only informs. */
export function TaskWait(props: { session?: WorkerSession; wake?: Wake }) {
  const rows = () => (props.session?.catalog?.()?.tasks ?? []).filter((task) => task.status === "waiting");
  const set = (id: number, checkBack: boolean) => props.wake?.reminders?.find((item) => item.task === id && item.checkBack === checkBack);
  const remind = (id: number) => {
    const own = set(id, false);
    return own && !own.told ? `Tyller reminds you ${reminderTime(own.due)}.` : "";
  };
  return (
    <Show when={rows().length}>
      <Popover label="Waiting tasks" class="w-80 max-w-[calc(100vw-2rem)] p-2 text-xs"
        trigger={({ id, open, toggle }) => (
          <StatusCount name={`${rows().length} waiting ${rows().length === 1 ? "task" : "tasks"}`} id={id} open={open()} toggle={toggle}>
            {rows().length} waiting
          </StatusCount>
        )}>
        {() => (
          <ul class="flex flex-col gap-2">
            <For each={rows()} keyed={(task) => task.id}>
              {(task) => (
                <li class="min-w-0 [overflow-wrap:anywhere]">
                  <strong>#{task().id} {task().title}</strong>
                  <Show when={noteOf(task())}>{(note) => <p>{note()}</p>}</Show>
                  <p class="text-koma-dim">
                    {[end(task(), props.wake, set(task().id, true)), remind(task().id), holder(task(), props.session), pull(task(), props.wake)]
                      .filter(Boolean).join(" ")}
                  </p>
                </li>
              )}
            </For>
          </ul>
        )}
      </Popover>
    </Show>
  );
}
