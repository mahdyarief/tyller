import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import {
  createMemo,
  createSignal,
  For,
  Loading,
  lazy,
  Match,
  Show,
  Switch,
} from "solid-js";
import { type BoardSend, createBoardRequests } from "./board/boardRequests";
import { CleanupNotice } from "./board/CleanupNotice";
import TaskRow, { TaskItemRow } from "./TaskRow";
import { statusLabel } from "./TaskStatus";
import { TaskSuggestions } from "./TaskSuggestions";
import { createTaskEntries } from "./taskEntries";
import type { TasksPageProps } from "./taskListState";
import { createTaskListState, rowKey } from "./taskListState";
import { maintainTaskOrder } from "./taskOrder";
import { createTaskReviews } from "./taskReviews";
import type { TaskItem, TaskStatus } from "./WorkerPanel";
import WorkerWorktrees from "./WorkerWorktrees";
import { needsYou } from "./waitingLabel";

const CleanupDialog = lazy(() => import("./board/CleanupDialog"));

export default function TasksPage(props: TasksPageProps) {
  const [cleaning, setCleaning] = createSignal(false);
  const taskState: ReturnType<typeof createTaskListState> =
    createTaskListState(props);
  const {
    closedOpen,
    liveTasks,
    session,
    setClosedOpen,
    hasTaskList,
    needs,
    now,
    canStart,
    continueTask,
    running,
    done,
    holdFocus,
    releaseFocus,
    setPlannedLimit,
    loadOlder,
    loadingOlder,
    olderError,
    opened,
    setConfirmOpen,
    setShowTrees,
    showTrees,
  } = taskState;
  maintainTaskOrder(taskState);
  const reviews = createTaskReviews(session);
  const taskEntries: ReturnType<typeof createTaskEntries> =
    createTaskEntries(taskState);
  const { needsSpoken, toggleOpened, openRow, setMenuOpen } = taskEntries;
  const entries = createMemo(taskEntries.entries);
  const visibleNeeds = createMemo(
    () =>
      new Set(
        entries().flatMap(({ task }) =>
          task && needsYou(task) ? [task.id] : [],
        ),
      ),
  );

  const hasWork = () =>
    hasTaskList()
      ? liveTasks().length > 0
      : !!(session.runs().length || session.catalog()?.finished?.length);
  const showTask = ({ id, status }: TaskItem) => {
    if (status === "planned")
      setPlannedLimit((limit) => Math.max(limit, liveTasks().length));
    openRow(id);
    setTimeout(() => {
      const row = taskState.listRef?.querySelector(`[data-task-id="${id}"]`);
      row?.scrollIntoView?.({ block: "nearest" });
      row
        ?.querySelector<HTMLElement>("button[aria-expanded]")
        ?.focus({ preventScroll: true });
    });
  };
  return (
    <section aria-label="Tasks" class="flex min-w-0 flex-col gap-3 md:gap-2!">
      <Show when={session.catalog() && !hasWork()}>
        <p class="break-words text-koma-dim">No tasks yet.</p>
      </Show>

      <Show
        when={hasTaskList()}
        fallback={
          <For each={[needs, running, done]}>
            {(rows) => {
              const label =
                rows === needs
                  ? "Needs you"
                  : rows === running
                    ? "Running"
                    : "Finished";
              return (
                <Show when={rows().length}>
                  <section
                    aria-label={label}
                    class="flex min-w-0 flex-col gap-1"
                  >
                    <h3 class="flex items-center gap-2 border-b border-koma-border pb-1 text-[11px] font-semibold text-koma-dim">
                      <span
                        class={rows === done ? "min-w-0 flex-1 truncate" : ""}
                      >
                        {label}
                      </span>
                      <span>{rows().length}</span>
                    </h3>
                    <For each={rows()} keyed={rowKey}>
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
              );
            }}
          </For>
        }
      >
        <Show
          when={session.catalog()?.canClear && session.catalog()?.cleanupAt}
        >
          {(at) => <CleanupNotice at={at()} review={() => setCleaning(true)} />}
        </Show>
        <Show when={cleaning()}>
          <Loading>
            <CleanupDialog
              spaces={[
                {
                  ...session.scope,
                  key: session.key,
                  name: session.props.name ?? "This Space",
                },
              ]}
              leftOut={[]}
              requests={createBoardRequests(session.send as BoardSend)}
              close={() => setCleaning(false)}
            />
          </Loading>
        </Show>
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
            <For each={entries()} keyed={(entry) => entry.key}>
              {(entry) => (
                <Switch>
                  <Match when={entry().kind === "header"}>
                    <h3 class="sticky -top-3 z-[1] flex min-h-7 min-w-0 items-center gap-2 border-b border-koma-border bg-koma-panel text-[11px] font-semibold text-koma-dim">
                      <span
                        class={
                          entry().group === "needs_you" ? "text-koma-fg" : ""
                        }
                      >
                        {entry().group === "closed"
                          ? "Finished"
                          : statusLabel(entry().group as TaskStatus)}
                      </span>
                      <span class="font-normal tabular-nums">
                        {entry().count}
                        {entry().more ? "+" : ""}
                      </span>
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
                            onClick={() => setCleaning(true)}
                          >
                            Clean up
                          </Button>
                        </Show>
                      </Show>
                    </h3>
                  </Match>
                  <Match when={entry().kind === "suggestions"}>
                    <TaskSuggestions
                      session={session}
                      onOpen={showTask}
                      visibleNeeds={visibleNeeds()}
                    />
                  </Match>
                  <Match when={entry().key === "m:closed"}>
                    <div class="flex min-w-0 flex-col gap-1 py-1">
                      <Show when={olderError()}>
                        <p role="alert" class="break-words text-koma-dim">
                          {olderError()}
                        </p>
                      </Show>
                      <Button
                        variant="ghost"
                        class="self-start"
                        disabled={loadingOlder()}
                        onClick={() => void loadOlder()}
                      >
                        {olderError() ? "Try again" : "Show more"}
                      </Button>
                    </div>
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
                      review={reviews.review(entry().task!)}
                      asked={reviews.asked(entry().task!)}
                      now={now}
                      opened={opened().has(entry().task!.id)}
                      onToggleOpened={() => toggleOpened(entry().task!.id)}
                      onOpen={() => openRow(entry().task!.id)}
                      onOpenTask={showTask}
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
        when={hasWork() && session.onOpenWorktree && session.worktreeRoot()}
        keyed
      >
        {(folder) => (
          <Disclosure
            onToggle={(e) => setShowTrees(e.currentTarget.open)}
            summary="Isolated Git worktrees"
          >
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
