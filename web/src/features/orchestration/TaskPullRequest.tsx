import { checksName, stateName } from "@/features/github";
import { Button } from "@/ui/button";
import { Popover } from "@/ui/popover";
import { For, Show } from "solid-js";
import {
  type CheckActions,
  type CheckProps,
  createCheckActions,
} from "./checkActions";
import { reminderTime } from "./coordinator-chat/Reminders";
import { StatusCount } from "./coordinator-chat/StatusCount";
import { hasChecks, openTask, type PullRow, repository } from "./taskChecks";
import { durations, WaitList, WaitSetup } from "./WaitList";

export { pullRows } from "./taskChecks";

function about(row: PullRow) {
  const seen = row.seen;
  if (row.foreign) return "Reference only · another repository";
  if (!seen)
    return row.read?.stale
      ? "Read failed · no successful check"
      : "Not read yet";
  const state =
    seen.state === "closed" ? "Closed without merge" : stateName[seen.state];
  const checks = seen.checks
    ? checksName[seen.checks].toLowerCase()
    : "unknown";
  const status = row.read?.stale ? "Out of date · " : "";
  return `${status}${state}, checks: ${checks} at ${seen.head.slice(0, 7) || "unknown head"}, read ${reminderTime(seen.at)}`;
}

function Pull(props: { row: PullRow; actions: CheckActions; canAct: boolean }) {
  const a = props.actions;
  const r = () => props.row;
  const task = () => r().task;
  const duration = () => durations.find((d) => d.value === a.delay())?.label;
  const watching = () => a.scheduled(task(), r());
  const time = () => `in ${duration()}`;
  return (
    <li class="flex flex-col gap-1 border-t border-koma-border pt-2">
      <p class="font-semibold">
        Task #{task().id} · PR #{r().number}
        <Show when={task().title}> · {task().title}</Show>
        <Show when={r().local && openTask(task())}> · Required</Show>
      </p>
      <Show when={!r().local}>
        <p class="text-koma-dim">{r().repo ?? "Repository unverified"}</p>
      </Show>
      <p class="tabular-nums">{about(r())}</p>
      <Show when={props.canAct && !r().foreign}>
        <div class="flex flex-wrap gap-1 pointer-coarse:gap-2">
          <Show when={a.readable(r())}>
            <Button
              size="sm"
              variant="outline"
              class="pointer-coarse:my-2"
              aria-label={`Refresh pull request #${r().number}`}
              disabled={a.reading(r())}
              onClick={() => a.read(r())}
            >
              {a.reading(r()) ? "Reading…" : "Refresh"}
            </Button>
            <Show when={r().local && a.mayWait() && openTask(task())}>
              <Button
                size="sm"
                variant="outline"
                class="pointer-coarse:my-2"
                disabled={a.changing(task(), r()) || watching()}
                aria-label={`Check pull request #${r().number} once ${time()} for task #${task().id}`}
                onClick={() => a.schedule(task(), r())}
              >
                {watching() ? "Check scheduled" : "Check once"}
              </Button>
            </Show>
          </Show>
          <Show when={openTask(task())}>
            <Button
              size="sm"
              variant="ghost"
              class="pointer-coarse:my-2"
              disabled={a.reminding(task()) || a.reminded(task().id)}
              aria-label={`Remind me of pull request #${r().number} ${time()} for task #${task().id}`}
              onClick={() => a.remind(r())}
            >
              {a.reminded(task().id)
                ? "Task reminder set"
                : `Remind me ${time()}`}
            </Button>
          </Show>
        </div>
      </Show>
    </li>
  );
}

function ChecksPanel(props: CheckProps) {
  const a = createCheckActions(props);
  const modern = () => hasChecks(props.wake);
  const count = () => a.rows().length;
  const pulls = () =>
    count() === 1 ? "1 pull request" : `${count()} pull requests`;
  const label = () => (modern() ? "Checks and waits" : "Pull requests");
  const repo = () => repository(props.wake?.pullRepo);
  const latest = () =>
    a
      .rows()
      .reduce(
        (at, r) => Math.max(at, r.read?.lastSuccess ?? r.seen?.at ?? 0),
        0,
      );
  const title = () =>
    a.active().length ? `Checks · ${a.active().length} active` : "Checks";
  return (
    <Show when={count() || modern()}>
      <Popover
        label={label()}
        class="w-96 max-w-[calc(100vw-2rem)] p-3 text-xs"
        trigger={({ id, open, toggle }) => (
          <StatusCount
            id={id}
            open={open()}
            toggle={toggle}
            name={
              modern() ? `${label()} · ${a.active().length} active` : pulls()
            }
          >
            {modern() ? title() : pulls()}
          </StatusCount>
        )}
      >
        {(close) => (
          <fieldset
            aria-label={label()}
            class="flex min-w-0 flex-col gap-3 [overflow-wrap:anywhere]"
            onKeyDown={(event) => {
              // An open Select owns Escape in its own portal.
              if (
                event.key !== "Escape" ||
                event.defaultPrevented ||
                event.isComposing ||
                !event.currentTarget.contains(event.target)
              )
                return;
              event.preventDefault();
              event.stopPropagation();
              close();
            }}
          >
            <Show
              when={modern()}
              fallback={
                <p class="text-koma-dim">
                  Tyller does not watch GitHub. It reads a pull request when you
                  refresh.
                </p>
              }
            >
              <div class="flex flex-col gap-1">
                <h2 class="text-sm font-semibold">
                  {label()} · {props.space || "This Space"}
                </h2>
                <p>{repo() ?? "Repository unverified"}</p>
                <p class="tabular-nums text-koma-dim">
                  {props.wake?.canReadPull && props.canAct
                    ? "Local PR reads available"
                    : "Local PR reads unavailable"}{" "}
                  · No GitHub events ·{" "}
                  {latest()
                    ? `Last successful read ${reminderTime(latest())}`
                    : "No successful read yet"}
                </p>
                <Show
                  when={
                    !repo() &&
                    props.wake?.canReadPull &&
                    props.canAct &&
                    count()
                  }
                >
                  <p>
                    Refresh a linked PR to check which repository this Space
                    uses.
                  </p>
                </Show>
                <Show when={!props.canAct}>
                  <p>View only. Ask the Space owner to make changes.</p>
                </Show>
                <Show when={props.canAct && !a.mayWait()}>
                  <p>Task waits unavailable in this Space.</p>
                </Show>
                <Show
                  when={a.mayWait() || a.active().length || a.finished().length}
                >
                  <p class="text-koma-dim">
                    Runs on this host. Results go to the task and this Space’s
                    Coordinator chat.
                  </p>
                </Show>
              </div>
              <WaitList actions={a} />
              <Show
                when={
                  props.canAct &&
                  (a.mayWait() ||
                    a.rows().some((r) => !r.foreign && openTask(r.task)))
                }
              >
                <WaitSetup actions={a} tasks={props.tasks} />
              </Show>
            </Show>
            <Show when={count()}>
              <section
                class="flex flex-col gap-1 border-t border-koma-border pt-3"
                aria-label="Linked pull requests"
              >
                <h3 class="font-semibold">{pulls()}</h3>
                <Show when={modern() && repo()}>
                  <p class="text-koma-dim">
                    Automatic completion requires every linked PR in this
                    repository to merge. Passing checks alone cannot finish the
                    task.
                  </p>
                </Show>
                <Show when={modern() && props.canAct}>
                  <p class="text-koma-dim">
                    Remind me sends a local reminder only.
                    <Show
                      when={
                        a.mayWait() &&
                        a.rows().some((r) => r.local && a.readable(r))
                      }
                    >
                      {" "}
                      Check once reads the PR at the deadline.
                    </Show>
                  </p>
                </Show>
                <ul class="flex flex-col gap-2">
                  <For
                    each={a.rows()}
                    keyed={(row) => JSON.stringify([row.task.id, row.link])}
                  >
                    {(row) => (
                      <Pull row={row()} actions={a} canAct={props.canAct} />
                    )}
                  </For>
                </ul>
              </section>
            </Show>
            <Show when={a.failure() || a.notice()}>
              <div class="sticky bottom-0 bg-popover py-1 font-medium">
                <Show
                  when={a.failure()}
                  fallback={<p role="status">{a.notice()}</p>}
                >
                  {(message) => <p role="alert">{message()}</p>}
                </Show>
              </div>
            </Show>
          </fieldset>
        )}
      </Popover>
    </Show>
  );
}

export function TaskPullRequest(props: CheckProps) {
  return (
    <Show
      keyed
      when={JSON.stringify([props.space, props.context, props.wake?.pullRepo])}
    >
      {(_key: string) => <ChecksPanel {...props} />}
    </Show>
  );
}
