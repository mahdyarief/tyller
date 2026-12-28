import { agentSettings, enabledAgentProfiles } from "@/features/agents";
import { quietWorker } from "./workerStatus";
import { createMemo, createEffect, createSignal, onCleanup } from "solid-js";
import { continueRow, createMinuteClock, finishedTask, isTypingPaste, runTask, type TaskRowData } from "./TaskRowModel";
import type { Run, TaskItem, WorkerSession } from "./WorkerPanel";

const DONE_RUN_STATES = new Set([
  "failed",
  "done",
  "stopped",
  "ended",
  "unknown",
  "complete",
]);

function awaitingReview(task: TaskItem) {
  return (task.setBy === "tyller" || task.setBy === "terax") &&
    task.note === "Reported, coordinator checks it";
}

export function needsCheck(task: TaskItem, run: Run | undefined, now: number) {
  return (task.status === "in_progress" || task.status === "needs_you") &&
    !task.reason && run?.status === "running" && quietWorker(run, now);
}

function groupOf(task: TaskItem) {
  return task.status === "waiting" && awaitingReview(task) ? "needs_you" : task.status;
}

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

  if (task.reason === "approval" || task.reason === "stop") return;
  if (run?.recipient === "coordinator") return { text: "Waiting for coordinator’s answer" };
  if (task.reason === "brief" || task.reason === "question" || run?.status === "question")
    return run?.tabId != null ? { tab: run.tabId } : undefined;
  if (status === "needs_you") return { text: "Review task" };
  if (status === "planned") return { text: "Awaiting assignment" };
  if (status === "in_progress" && run) return { text: "Waiting for worker" };

  // A live "reported" can be progress. Only the host's review note or
  // a finished done record identifies a result awaiting review.
  const reviewNote = awaitingReview(task);
  if (status === "waiting" && id && (reviewNote || finished?.state === "done")) {
    const source = run ?? finished;
    const review = !!(source?.report || source?.artifact);
    return {
      text: review ? "" : "Review result",
      review,
      reviewNote,
    };
  }
  return { text: "Review task" };
}

export function rowKey(item: TaskRowData) {
  return `${item.kind}:${item.id}`;
}

export const GROUPS = [
  { key: "needs_you", label: "Needs you", status: "needs_you" },
  { key: "in_progress", label: "In progress", status: "in_progress" },
  { key: "waiting", label: "Waiting", status: "waiting" },
  { key: "planned", label: "Planned", status: "planned" },
] as const;

export type Entry = {
  key: string;
  kind: "header" | "more" | "task";
  group?: string;
  count?: number;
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
    if (!result) return false;
    if (result.canStart !== undefined) return result.canStart;
    if (result.canManage !== undefined) return result.canManage;
    return true;
  };
  /** Nothing has run here yet, so say how work starts. */
  const neverRan = () =>
    !!session.catalog() &&
    !session.runs().length &&
    !session.catalog()?.finished?.length &&
    !tasks()?.some((task) => task.runs?.length);

  const silent = (run: Run) => run.status === "running" && quietWorker(run, now());
  const needs = () =>
    session
      .runs()
      .filter(
        (run) =>
          silent(run) || run.status === "question" ||
          (run.status === "waiting_paste" && !isTypingPaste(run)),
      )
      .map(runTask);
  const done = () => [
    ...(session.catalog()?.finished ?? []).map(finishedTask),
    ...session
      .runs()
      .filter((run) => DONE_RUN_STATES.has(run.status))
      .map(runTask),
  ];
  const running = () =>
    session
      .runs()
      .filter(
        (run) =>
          !silent(run) && run.status !== "question" &&
          !DONE_RUN_STATES.has(run.status) &&
          (run.status !== "waiting_paste" || isTypingPaste(run)),
      )
      .map(runTask);

  function continueTask(item: TaskRowData) {
    const provider =
      item.provider ?? enabledAgentProfiles(agentSettings())[0]?.id ?? "claude";
    session.openContinue(continueRow(item), {
      provider,
      model: item.model,
      role: item.role ?? undefined,
      title: item.title,
      origin: item.id,
      ...(item.run?.canRetry && item.task != null ? { retryOf: item.id } : {}),
      task: item.task,
      tabName: item.tabName || "worker-1",
      brief: "",
    });
  }

  const liveTasks = () => tasks() ?? [];
  const byRun = createMemo(() => new Map(session.runs().map(run => [run.runId, run])));
  const taskGroup = (task: TaskItem) => {
    const id = task.runs?.at(-1);
    if (id && needsCheck(task, byRun().get(id), now())) return "needs_you";
    return groupOf(task);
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

  const buildOrder = () => {
    const keys: string[] = [];
    for (const group of GROUPS) {
      const list = openGroup(group.status);
      if (!list.length) continue;
      keys.push(`h:${group.key}`);
      const limit = group.key === "planned" ? plannedLimit() : list.length;
      for (const task of list.slice(0, limit)) keys.push(`t:${task.id}`);
      if (group.key === "planned" && list.length > limit)
        keys.push("m:planned");
    }
    const closed = closedTasks();
    if (closed.length) {
      keys.push("h:closed");
      for (const task of closed)
        if (closedOpen() || holdsBox(task.id)) keys.push(`t:${task.id}`);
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
  let lastLimit = -1;
  let lastClosed = false;
  let knownIds = new Set<number>();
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
    get knownIds() { return knownIds; },
    set knownIds(value: typeof knownIds) { knownIds = value; },
    get lastLimit() { return lastLimit; },
    set lastLimit(value: typeof lastLimit) { lastLimit = value; },
    get lastClosed() { return lastClosed; },
    set lastClosed(value: typeof lastClosed) { lastClosed = value; },
    session,
    setClosedOpen,
    setOpened,
    closedTasks,
    taskGroup,
    openGroup,
    setMenuIds,
    neverRan,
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
