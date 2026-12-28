import { waitingLabel } from "./waitingLabel";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { agentName } from "./AgentSelect";
import { startReason } from "./StartWait";
import { pasteHint } from "./PasteText";
import type { Run, TaskStatus } from "./WorkerPanel";
import { quietWorker } from "./workerStatus";
import { taskNextAction } from "./taskListState";
import { taskLiveRun } from "./TaskItemRow";
import { canFollowUp } from "./WorkerHandoff";
import type { TaskItemRowProps } from "./TaskItemRow";
import { taskAttempts, formatTaskTime, pasteStateLine, reachNotice, isTypingPaste } from "./TaskRowModel";
import type { TaskRowData } from "./TaskRowModel";

export function createTaskItemRow(props: TaskItemRowProps) {
  const session = props.session;
  let rowRef: HTMLElement | undefined;
  const [ownNow, setOwnNow] = createSignal(Date.now());
  if (props.now === undefined) {
    const timer = setInterval(() => setOwnNow(Date.now()), 60_000);
    onCleanup(() => clearInterval(timer));
  }
  const now = () =>
    typeof props.now === "function" ? props.now() : (props.now ?? ownNow());
  const task = () => props.task;
  const title = () => task().title.trim() || `Task ${task().id}`;
  const runsForTask = () => {
    const found: Run[] = [];
    for (const id of task().runs ?? []) {
      const run = session.runs().find((item) => item.runId === id);
      if (run) found.push(run);
    }
    return found;
  };
  const attempts = createMemo(() =>
    taskAttempts(task().runs ?? [], session.runs(), session.catalog()?.finished ?? [], !!props.opened),
  );
  const newest = () => attempts().current?.run;
  const lastFinished = () => {
    const item = attempts().current;
    return item?.kind === "finished" ? item : undefined;
  };
  const quiet = () => quietWorker(newest(), task());
  const pill = () => {
    const { status, reason } = task();
    if (status === "done" || status === "canceled") return;
    if (reason === "approval") return "Waiting for approval";
    if (reason === "question" || newest()?.status === "question") return "Question";
    if (newest()?.status === "failed" || lastFinished()?.state === "failed") return "Failed";
    if (quiet()) return "Needs check";
    if (status === "in_progress") return "Running";
    return waitingLabel(task(), newest(), lastFinished()?.state);
  };
  const nextAction = createMemo(() =>
    taskNextAction(task(), newest(), lastFinished()),
  );
  const liveRun = () => taskLiveRun(task(), session.runs());
  const takenOver = () => {
    const run = liveRun();
    return !!run && run.canStop === false && run.canSend === false;
  };
  const canStopRun = (run: Run | undefined) => !!run && run.canStop !== false;
  const stopRun = () => {
    const run = newest();
    return run && run.canStop === true ? run : undefined;
  };
  const active = () => !!liveRun();
  const time = () => {
    const run = newest();
    if (run) {
      const at = active()
        ? (run.startedAt ?? run.updatedAt)
        : (run.updatedAt ?? run.startedAt);
      return formatTaskTime(at, now(), active());
    }
    const ended = lastFinished();
    if (ended)
      return formatTaskTime(ended.endedAt ?? ended.startedAt, now(), false);
    if (task().status === "in_progress")
      return formatTaskTime(task().updatedAt ?? task().createdAt, now(), true);
    return "";
  };
  const meta = () => {
    const run = newest();
    const ended = lastFinished();
    const parts: string[] = [];
    if (run) {
      parts.push(run.tabName || run.role || "worker");
      if (run.provider) parts.push(agentName(run.provider));
      if (run.free) parts.push("Free");
      const at = time();
      if (at) parts.push(at);
      return parts.join(" · ");
    }
    if (ended) {
      parts.push(ended.tabName || ended.role || "worker");
      if (ended.provider) parts.push(agentName(ended.provider));
      const at = time();
      if (at) parts.push(at);
      return parts.join(" · ");
    }
    if (task().status === "in_progress") {
      const at = time();
      return at ? `coordinator · ${at}` : "coordinator";
    }
    return "nobody yet";
  };
  const proposalForTask = () =>
    (props.proposals ?? []).find((item) => item.member?.task === task().id);
  const noteText = () => {
    if (task().status === "needs_you") {
      const reason = task().reason;
      if (reason === "question") {
        const report = newest()?.report ?? lastFinished()?.report;
        return `Question: ${report ?? (task().note || "Needs your answer")}`;
      }
      if (reason === "approval") {
        const name = proposalForTask()?.member?.tabName;
        if (!name) return "Awaiting approval";
        const bar = props.session.props.barInPanel
          ? "in the bar below."
          : "in the bar below the terminal.";
        return `Approve the worker ${name} ${bar}`;
      }
      if (reason === "stop") {
        const stop = session.catalog()?.stops?.find((item) => task().runs?.includes(item.runId));
        return stop
          ? `Review the stop request for ${stop.tabName} in the approval bar.`
          : task().note || "Stop requested";
      }
      if (reason === "brief") {
        const run = newest();
        if (startReason(run, task())) return "";
        return (
          (run ? pasteStateLine(run.pasteState) : undefined) ??
          pasteHint(run?.tabName)
        );
      }
      return task().note || (quiet() ? "" : "Needs you");
    }
    const note = task().note ?? "";
    const stopped = "Stopped by the coordinator";
    if (nextAction()?.reviewNote || note === nextAction()?.text)
      return lastFinished()?.stoppedBy ? stopped : "";
    // A reported task keeps its note when its worker is stopped.
    if (!lastFinished()?.stoppedBy || note.includes(stopped)) return note;
    return note ? `${note}. ${stopped}` : stopped;
  };
  const reach = () => {
    const source = newest() ?? lastFinished();
    if (!source) return undefined;
    return reachNotice(
      source.reach,
      source.provider ? agentName(source.provider) : source.tabName,
    );
  };
  const cancelBlocked = () => {
    const run = liveRun();
    if (!run || canStopRun(run) || takenOver()) return undefined;
    return "Stop permission needed";
  };
  const [ask, setAsk] = createSignal<{ kind: "stop" | "keep"; run: Run }>();
  createEffect(ask, (pending) => {
    props.onConfirmOpen?.(!!pending);
  });
  createEffect(ask, (pending) => {
    if (pending)
      rowRef
        ?.querySelector<HTMLButtonElement>("[data-back]")
        ?.focus({ preventScroll: true });
  });
  const [resultOpen, setResultOpen] = createSignal(true);
  const [writing, setWriting] = createSignal<string>();
  const asking = () => {
    const run = newest();
    const closed = task().status === "done" || task().status === "canceled";
    const reason = task().reason;
    return run?.status === "question" && !closed && (!reason || reason === "question")
      ? run
      : undefined;
  };
  const writes = () => {
    const run = liveRun();
    return run?.canSend && !run.byHand ? run : undefined;
  };
  const writesNow = () => {
    const run = writes();
    return run && (asking() || writing() === run.runId) ? run : undefined;
  };
  const [notCopied, setNotCopied] = createSignal(false);
  const waitingBrief = () => {
    const run = newest();
    const { status, reason } = task();
    return status !== "done" && status !== "canceled" && (!reason || reason === "brief") &&
      run?.status === "waiting_paste" && !isTypingPaste(run);
  };
  // Freebuff's card has one button; the others are in its menu.
  createEffect(waitingBrief, (waiting) => {
    if (waiting) props.onOpen?.();
  });
  const stopTarget = () => {
    const pending = session.confirmStop();
    if (!pending) return undefined;
    return runsForTask().some((run) => run.runId === pending.runId)
      ? pending
      : undefined;
  };

  function pickStatus(status: TaskStatus) {
    const current = task();
    if (status === current.status) return;
    const run = liveRun();
    if (status === "canceled" && run) {
      if (run.canStop !== false) {
        setAsk({ kind: "stop", run });
        return;
      }
      if (run.canStop === false && run.canSend === false) {
        setAsk({ kind: "keep", run });
        return;
      }
      return;
    }
    void session.setTaskStatus(current.id, current.revision, status);
  }
  function confirmCancel() {
    const pending = ask();
    if (!pending) return;
    setAsk(undefined);
    void session.setTaskStatus(
      task().id,
      task().revision,
      "canceled",
      pending.kind === "stop",
    );
  }
  function stopWorker(run: Run) {
    session.setConfirmStop({
      runId: run.runId,
      tabName: run.tabName,
      provider: run.provider,
      revision: run.revision,
    });
  }
  function move(kind: "takeover" | "returnRun", run: Run) {
    void session.act({ kind, runId: run.runId, revision: run.revision });
  }
  function rowData(): TaskRowData {
    const run = newest();
    if (run) {
      return {
        kind: "run",
        id: run.runId,
        title: task().title,
        tabName: run.tabName ?? "worker-1",
        provider: run.provider,
        model: run.model,
        role: run.role,
        state: run.status ?? task().status,
        task: task().id,
        run,
      };
    }
    const ended = lastFinished();
    return {
      kind: "finished",
      id: ended?.id ?? `task-${task().id}`,
      title: task().title,
      tabName: ended?.tabName ?? "worker-1",
      provider: ended?.provider,
      model: ended?.model,
      role: ended?.role,
      state: ended?.state ?? task().status,
      task: task().id,
    };
  }
  const openTabId = () => liveRun()?.tabId ?? newest()?.tabId;
  const canContinue = () => {
    if (!props.onContinue || liveRun()) return false;
    const draft = session.continuing();
    const retry = draft?.row === `task:${task().id}` && draft.member.retryOf;
    if (retry && (!newest()?.canRetry || newest()?.runId !== retry)) return false;
    return canFollowUp(newest(), lastFinished()?.state);
  }
  const hasActions = () =>
    openTabId() !== undefined ||
    !!stopRun() ||
    !!newest()?.canTakeover ||
    !!newest()?.canReturn ||
    canContinue();
  const reportText = () => newest()?.report ?? lastFinished()?.report;
  const artifactPath = () => newest()?.artifact ?? lastFinished()?.artifact;
  const showViewResult = () => {
    const run = newest();
    if (run)
      return (!liveRun() || !!run.complete) && (!!run.report || !!run.artifact);
    const ended = lastFinished();
    return !!ended && (!!ended.report || !!ended.artifact);
  };

  const [statusMenuOpen, setStatusMenuOpen] = createSignal(false);
  const [moreMenuOpen, setMoreMenuOpen] = createSignal(false);
  createEffect(
    () => statusMenuOpen() || moreMenuOpen(),
    (open) => {
      props.onMenuOpen?.(task().id, open);
    },
  );
  onCleanup(() => {
    props.onMenuOpen?.(task().id, false);
    if (ask()) props.onConfirmOpen?.(false);
  });
  return {
    get rowRef() { return rowRef; },
    set rowRef(value: typeof rowRef) { rowRef = value; },
    task,
    session,
    cancelBlocked,
    pickStatus,
    setStatusMenuOpen,
    title,
    meta,
    hasActions,
    setMoreMenuOpen,
    openTabId,
    newest,
    setNotCopied,
    writesNow,
    writes,
    setWriting,
    stopRun,
    stopWorker,
    move,
    canContinue,
    rowData,
    attempts,
    checkoutWarning: () => {
      const checkout = task().checkout ?? newest()?.checkout;
      return checkout?.dirty || checkout?.lowDisk || checkout?.history?.length;
    },
    pill,
    quiet,
    nextAction,
    focusDecision() {
      const tab = nextAction()?.tab;
      if (tab != null) session.focus(tab);
    },
    reviewResult() {
      setResultOpen(true);
      props.onOpen?.();
    },
    noteText,
    writing,
    asking,
    notCopied,
    ask,
    confirmCancel,
    setAsk,
    stopTarget,
    resultOpen,
    reportText,
    artifactPath,
    lastFinished,
    waitingBrief,
    showViewResult,
    setResultOpen,
    reach,
  };
}
