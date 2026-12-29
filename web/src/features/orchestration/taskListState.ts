import { agentSettings, enabledAgentProfiles } from "@/features/agents";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { createOlderTasks } from "./olderTasks";
import { continueRow, createMinuteClock, DONE_STATES, finishedTask, isTypingPaste, runTask, type TaskRowData } from "./TaskRowModel";
import type { Run, TaskItem, WorkerSession } from "./WorkerPanel";
import { awaitingReview, waitingLabel } from "./waitingLabel";
import { quietWorker } from "./workerStatus";

export function taskNextAction(
  task: TaskItem,
  run: Run | undefined,
  finished: TaskRowData | undefined,
) {
  const status = task.stored ?? task.status;
  const automatic = task.setBy === "tyller" || task.setBy === "terax";
  const id = task.runs?.at(-1);
  if (status === "done" || status === "canceled")
    return status === "done" && automatic && id
      ? { text: "Worker reported done" }
      : undefined;

  if (task.snoozedUntil || task.reason === "approval" || task.reason === "stop") return;
  if (run?.recipient === "coordinator") return { text: "Waiting for coordinator’s answer" };
  if (task.reason === "brief" || task.reason === "question" || run?.status === "question")
    return run?.tabId != null ? { tab: run.tabId } : undefined;
  if (status === "needs_you") return { text: "Review task" };
  if (status === "planned") return { text: "Awaiting assignment" };
  if (status === "in_progress") return run ? { text: "Waiting for worker" } : undefined;

  // A live "reported" can be progress. Only the host's review note or
  // a finished done record identifies a result awaiting review.
  if (status === "waiting" && id && (awaitingReview(task) || finished?.state === "done")) {
    const source = run ?? finished;
    const review = !!(source?.report || source?.artifact);
    return { text: review ? "" : "Review result", review };
  }
  return { text: "Review task" };
}

export function rowKey(item: TaskRowData) {
  return `${item.kind}:${item.id}`;
}

export const GROUPS = ["needs_you", "in_progress", "waiting", "planned"] as const;

export type Entry = {
  key: string;
  kind: "header" | "more" | "task";
  group?: string;
  count?: number;
  /** The count is only of the tasks read so far. */
  more?: boolean;
  remaining?: number;
  task?: TaskItem;
};

export type TasksPageProps = { session: WorkerSession };

export function createTaskListState(props: TasksPageProps) {
  const session = props.session;
  const now = createMinuteClock();
  const [showTrees, setShowTrees] = createSignal(false);
  const [closedOpen, setClosedOpen] = createSignal(false);
  const [plannedLimit, setPlannedLimit] = createSignal(10);
  const [opened, setOpened] = createSignal<Set<number>>(new Set());
  const [menuIds, setMenuIds] = createSignal<Set<number>>(new Set());
  const [confirmOpen, setConfirmOpen] = createSignal(false);
  const [focusLocked, setFocusLocked] = createSignal(false);
  let listRef: HTMLDivElement | undefined;
  let focusTimer: ReturnType<typeof setTimeout> | undefined;
  const clearFocusTimer = () => {
    if (focusTimer !== undefined) {
      clearTimeout(focusTimer);
      focusTimer = undefined;
    }
  };
  const holdFocus = () => {
    clearFocusTimer();
    setFocusLocked(true);
    focusTimer = setTimeout(() => {
      focusTimer = undefined;
      setFocusLocked(false);
    }, 5000);
  };
  const releaseFocus = () => {
    clearFocusTimer();
    setFocusLocked(false);
  };
  onCleanup(clearFocusTimer);
  createEffect(
    () => session.key,
    () => {
      setMenuIds(new Set<number>());
      setConfirmOpen(false);
    },
  );
  const tasks = () => session.catalog()?.tasks;
  const hasTaskList = () => tasks() !== undefined;

  const canStart = () => {
    const result = session.catalog();
    return !!result && (result.canStart ?? result.canManage ?? true);
  };
  const needsOwner = (run: Run) =>
    quietWorker(run) || run.status === "question" ||
    (run.status === "waiting_paste" && !isTypingPaste(run));
  const needs = () => session.runs().filter(needsOwner).map(runTask);
  const done = () => [
    ...(session.catalog()?.finished ?? []).map(finishedTask),
    ...session
      .runs()
      .filter((run) => DONE_STATES.has(run.status))
      .map(runTask),
  ];
  const running = () => session.runs()
    .filter((run) => !needsOwner(run) && !DONE_STATES.has(run.status))
    .map(runTask);

  function continueTask(item: TaskRowData) {
    const provider =
      item.provider ?? enabledAgentProfiles(agentSettings())[0]?.id ?? "claude";
    const retry = !!item.run?.canRetry && item.task != null;
    const reuse = retry ? undefined : liveTasks().find((task) => task.id === item.task)?.reuse;
    session.openContinue(continueRow(item), {
      provider: reuse?.provider ?? provider,
      model: reuse ? reuse.model ?? undefined : item.model,
      role: (reuse ?? item).role ?? undefined,
      title: item.title,
      origin: reuse?.runId ?? item.id,
      ...(retry ? { retryOf: item.id } : {}),
      ...(reuse?.placement ? { placement: reuse.placement } : {}),
      task: item.task,
      tabName: reuse?.name ?? (item.tabName || "worker-1"),
      brief: "",
    });
  }

  const olderTasks = createOlderTasks({
    list: () => session.catalog(),
    read: (before) => session.send({ ...session.scope, kind: "closedTasks", before }),
  });
  /** The list and the older closed tasks read so far; the list counts. */
  const liveTasks = createMemo(() => {
    const listed = tasks() ?? [];
    const older = olderTasks.older();
    if (!older.length) return listed;
    const ids = new Set(listed.map((task) => task.id));
    return [...listed, ...older.filter((task) => !ids.has(task.id))];
  });
  const byRun = createMemo(() => new Map(session.runs().map(run => [run.runId, run])));
  const taskGroup = (task: TaskItem) => {
    const id = task.runs?.at(-1);
    const run = id ? byRun().get(id) : undefined;
    if (waitingLabel(task, run) || quietWorker(run, task)) return "needs_you";
    return task.status;
  };
  const openGroup = (status: string) => {
    const list = liveTasks().filter(
      (task) =>
        taskGroup(task) === status &&
        task.status !== "done" &&
        task.status !== "canceled",
    );
    return list.sort((a, b) => a.id - b.id);
  };
  const closedTasks = () =>
    liveTasks()
      .filter((task) => task.status === "done" || task.status === "canceled")
      .sort(
        (a, b) =>
          (b.updatedAt ?? b.createdAt ?? b.id) -
            (a.updatedAt ?? a.createdAt ?? a.id) || b.id - a.id,
      );

  /** A task with the open box stays visible when it closes meanwhile. */
  const holdsBox = (id: number) => session.continuing()?.member.task === id;

  const buildOrder = (known?: Set<number>) => {
    const keys: string[] = [];
    for (const group of GROUPS) {
      const list = openGroup(group);
      if (!list.length) continue;
      keys.push(`h:${group}`);
      const limit = group === "planned" ? plannedLimit() : list.length;
      for (const [i, task] of list.entries())
        if (i < limit || (known && !known.has(task.id))) keys.push(`t:${task.id}`);
      if (group === "planned" && list.length > limit)
        keys.push("m:planned");
    }
    const closed = closedTasks();
    if (closed.length) {
      keys.push("h:closed");
      for (const task of closed)
        if (closedOpen() || holdsBox(task.id)) keys.push(`t:${task.id}`);
      if (closedOpen() && olderTasks.hasOlder()) keys.push("m:closed");
    }
    return keys;
  };

  const locked = () =>
    menuIds().size > 0 ||
    confirmOpen() ||
    focusLocked() ||
    !!session.confirmStop() ||
    !!session.continuing();
  const [order, setOrder] = createSignal<string[]>([]);
  return {
    get listRef() { return listRef; },
    set listRef(value: typeof listRef) { listRef = value; },
    setOrder,
    holdsBox,
    buildOrder,
    plannedLimit,
    closedOpen,
    locked,
    liveTasks,
    order,
    session,
    setClosedOpen,
    setOpened,
    closedTasks,
    ...olderTasks,
    openGroup,
    setMenuIds,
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
    opened,
    setConfirmOpen,
    setShowTrees,
    showTrees,
  };
}
