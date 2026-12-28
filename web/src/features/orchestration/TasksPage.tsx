import { Disclosure } from "@/ui/disclosure";
import { Button } from "@/ui/button";
import { For, Match, Show, Switch } from "solid-js";
import TaskRow, { TaskItemRow } from "./TaskRow";
import { createTaskListState, rowKey } from "./taskListState";
import type { Entry, TasksPageProps } from "./taskListState";
import { maintainTaskOrder } from "./taskOrder";
import { createTaskEntries } from "./taskEntries";
import WorkerWorktrees from "./WorkerWorktrees";

// Keep stable task keys and the planned-page limit while combining active groups.
function indexEntries(entries: Entry[]) {
  const result: Entry[] = [];
  let running: Entry | undefined;
  for (const entry of entries) {
    if (entry.kind !== "header" || entry.group === "needs_you" || entry.group === "closed") {
      result.push(entry);
    } else {
      if (!running) {
        running = { key: "h:running", kind: "header", group: "running", count: 0 };
        result.push(running);
      }
      running.count = (running.count ?? 0) + (entry.count ?? 0);
    }
  }
  return result;
}

export default function TasksPage(props: TasksPageProps) {
  const taskState: ReturnType<typeof createTaskListState> = createTaskListState(props);
  const { closedOpen, liveTasks, session, setClosedOpen, hasTaskList, needs, now, canStart, continueTask, running, done, holdFocus, releaseFocus, setPlannedLimit, opened, setConfirmOpen, setShowTrees, showTrees } = taskState;
  maintainTaskOrder(taskState);
  const taskEntries: ReturnType<typeof createTaskEntries> = createTaskEntries(taskState);
  const { needsSpoken, entries, toggleOpened, openRow, setMenuOpen } = taskEntries;

  const hasWork = () => hasTaskList()
    ? liveTasks().length > 0
    : !!(session.runs().length || session.catalog()?.finished?.length);
  return (
    <section aria-label="Tasks" class="flex min-w-0 flex-col gap-3">
      <Show when={session.catalog() && !hasWork()}>
        <p class="break-words text-koma-dim">
          No tasks yet.
        </p>
      </Show>

      <Show
        when={hasTaskList()}
        fallback={
          <>
            <Show when={needs().length > 0}>
              <section
                aria-label="Needs you"
                class="flex min-w-0 flex-col gap-1"
              >
                <h3 class="flex items-center gap-2 border-b border-koma-border pb-1 text-[11px] font-semibold text-koma-dim">
                  <span>Needs you</span>
                  <span>{needs().length}</span>
                </h3>
                <For each={needs()} keyed={(item) => rowKey(item)}>
                  {(item) => (
                    <TaskRow
                      item={item()}
                      session={session}
                      now={now}
                      onContinue={canStart() ? continueTask : undefined}
                    />
                  )}
                </For>
              </section>
            </Show>
            <Show when={running().length > 0}>
              <section aria-label="Running" class="flex min-w-0 flex-col gap-1">
                <h3 class="flex items-center gap-2 border-b border-koma-border pb-1 text-[11px] font-semibold text-koma-dim">
                  <span>Running</span>
                  <span>{running().length}</span>
                </h3>
                <For each={running()} keyed={(item) => rowKey(item)}>
                  {(item) => (
                    <TaskRow
                      item={item()}
                      session={session}
                      now={now}
                      onContinue={canStart() ? continueTask : undefined}
                    />
                  )}
                </For>
              </section>
            </Show>
            <Show when={done().length > 0}>
              <section
                aria-label="Finished"
                class="flex min-w-0 flex-col gap-1"
              >
                <h3 class="flex items-center gap-2 border-b border-koma-border pb-1 text-[11px] font-semibold text-koma-dim">
                  <span class="min-w-0 flex-1 truncate">Finished</span>
                  <span>{done().length}</span>
                  <Show when={session.catalog()?.canClear}>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={session.busy()}
                      onClick={() => void session.clearTasks()}
                    >
                      Clear
                    </Button>
                  </Show>
                </h3>
                <For each={done()} keyed={(item) => rowKey(item)}>
                  {(item) => (
                    <TaskRow
                      item={item()}
                      session={session}
                      now={now}
                      onContinue={canStart() ? continueTask : undefined}
                    />
                  )}
                </For>
              </section>
            </Show>
          </>
        }
      >
        <Show when={liveTasks().length > 0}>
          <div role="status" aria-live="polite" class="sr-only">
            {needsSpoken()}
          </div>
          <div
            ref={(el) => {
              taskState.listRef = el;
            }}
            role="list"
            aria-label="Task list"
            class="agents-task-list min-w-0"
            onFocusIn={() => holdFocus()}
            onFocusOut={(event) => {
              const next = event.relatedTarget as Node | null;
              if (!next || !taskState.listRef?.contains(next)) releaseFocus();
            }}
            onKeyDown={() => holdFocus()}
            onPointerDown={() => holdFocus()}
            onClick={() => holdFocus()}
          >
            <For each={indexEntries(entries())} keyed={(entry) => entry.key}>
              {(entry) => (
                <Switch>
                  <Match when={entry().kind === "header"}>
                    <h3 class="flex min-w-0 items-center gap-2 border-b border-koma-border pt-2 pb-1 text-[11px] font-semibold text-koma-dim">
                      <span>{entry().group === "closed" ? "Finished" : entry().group === "needs_you" ? "Needs you" : "Running"}</span>
                      <span>{entry().count}</span>
                      <span class="min-w-0 flex-1" />
                      <Show when={entry().group === "closed"}>
                        <Button
                          size="sm"
                          variant="ghost"
                          onClick={() => setClosedOpen(!closedOpen())}
                        >
                          {closedOpen() ? "Hide" : "Show"}
                        </Button>
                        <Show when={session.catalog()?.canClear}>
                          <Button
                            size="sm"
                            variant="ghost"
                            disabled={session.busy()}
                            onClick={() => void session.clearTasks()}
                          >
                            Clear
                          </Button>
                        </Show>
                      </Show>
                    </h3>
                  </Match>
                  <Match when={entry().kind === "more"}>
                    <div class="py-1">
                      <Button
                        variant="ghost"
                        onClick={() => setPlannedLimit((limit) => limit + 20)}
                      >
                        Show {Math.min(20, entry().remaining ?? 0)} more
                      </Button>
                    </div>
                  </Match>
                  <Match when={entry().kind === "task"}>
                    <TaskItemRow
                      task={entry().task!}
                      session={session}
                      now={now}
                      opened={opened().has(entry().task!.id)}
                      onToggleOpened={() => toggleOpened(entry().task!.id)}
                      onOpen={() => openRow(entry().task!.id)}
                      onMenuOpen={setMenuOpen}
                      onConfirmOpen={setConfirmOpen}
                      onContinue={canStart() ? continueTask : undefined}
                      proposals={session.catalog()?.proposals}
                    />
                  </Match>
                </Switch>
              )}
            </For>
          </div>
        </Show>
      </Show>

      <Show
        when={
          hasWork() &&
          session.onOpenWorktree &&
          session.worktreeRoot()
        }
        keyed
      >
        {(folder) => (
          <Disclosure onToggle={(e) => setShowTrees(e.currentTarget.open)} summary="Isolated Git worktrees">
            <Show when={showTrees()}>
              <WorkerWorktrees
                session={session}
                root={folder}
                spaceId={session.scope.spaceId}
                onOpen={(path) => session.onOpenWorktree?.(path)}
              />
            </Show>
          </Disclosure>
        )}
      </Show>
    </section>
  );
}
