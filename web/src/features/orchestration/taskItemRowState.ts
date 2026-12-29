import { createEffect, createMemo, createSignal, onCleanup, onSettled, useContext } from "solid-js";
import { agentName } from "./AgentSelect";
import { reviewing } from "./ApprovalBar";
import { approvalLabel, MAX_WORKERS } from "./approveGroup";
import { waiting } from "./coordinator-chat/OwnerQuestion";
import { OpenCoordinator } from "./coordinatorTab";
import { pasteHint } from "./PasteText";
import { startReason } from "./StartWait";
import type { TaskItemRowProps } from "./TaskItemRow";
import { copyBrief, taskLiveRun } from "./TaskItemRow";
import type { Step } from "./TaskLines";
import type { TaskRowData } from "./TaskRowModel";
import { conversationLabel, createMinuteClock, formatTaskTime, isTypingPaste, pasteStateLine, reachNotice, taskAttempts } from "./TaskRowModel";
import { mainLinks } from "./taskLinks";
import { taskNextAction } from "./taskListState";
import { taskEnded, taskResult } from "./taskOutcome";
import { askNote } from "./taskReviews";
import { canFollowUp } from "./WorkerHandoff";
import type { Run, TaskStatus } from "./WorkerPanel";
import { awaitingReview, waitingLabel, workerOutcome } from "./waitingLabel";
import { quietWorker } from "./workerStatus";

export function createTaskItemRow(props: TaskItemRowProps) {
  const session = props.session;
  let rowRef: HTMLElement | undefined;
  const now = createMinuteClock(props);
  const task = () => props.task;
  const title = () => task().title.trim() || `Task ${task().id}`;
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
    if (task().snoozedUntil) return "Snoozed";
    if (reason === "approval") return "Waiting for approval";
    if (reason === "brief" && waitingBrief()) return "Waiting for paste";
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
    const item = run ?? lastFinished();
    const number = `Task #${task().id}`;
    if (item) {
      const shown = attempts().current;
      return [
        item.tabName || item.role || "worker",
        item.provider && agentName(item.provider),
        (!closed() && workerOutcome(run, lastFinished()?.state)) || (run?.free && "Free"),
        time(),
        number,
        props.opened && shown?.retryOf && "Retry",
        props.opened && conversationLabel(shown?.conversation),
      ].filter(Boolean).join(" · ");
    }
    if (task().status === "in_progress")
      return ["coordinator", time(), number].filter(Boolean).join(" · ");
    return `nobody yet · ${number}`;
  };
  const closed = () => task().status === "done" || task().status === "canceled";
  /** What the edge of the card says before anything is read. */
  const accent = () => {
    if (closed()) return;
    if (pill() === "Failed") return "failed";
    return task().status === "needs_you" || quiet() ||
      waitingLabel(task(), newest(), lastFinished()?.state)
      ? "needs_you"
      : undefined;
  };
  const checkout = () => task().checkout ?? newest()?.checkout;
  const checkoutLine = () => {
    const value = checkout();
    return value && (value.branch ? `Worktree ${value.branch}` : "Shared folder");
  };
  const proposalForTask = () =>
    (props.proposals ?? []).find((item) => item.member?.task === task().id);
  const noteText = () => {
    if (closed() && task().setBy === "person") return "";
    if (task().status === "needs_you") {
      const reason = task().reason;
      if (reason === "question") {
        const report = newest()?.report ?? lastFinished()?.report;
        return `Question: ${report ?? (task().note || "Needs your answer")}`;
      }
      if (reason === "approval") {
        const proposal = proposalForTask();
        const name = proposal?.member?.tabName;
        if (!name || !proposal) return "Awaiting approval";
        const batch = props.proposals?.slice(0, MAX_WORKERS) ?? [];
        if (!batch.includes(proposal)) return "Awaiting approval";
        const inChat = reviewing(session.key, String(task().id), "");
        return `To approve ${name}, choose “${approvalLabel(batch.length, inChat)}”.`;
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
          (run?.canReport && run.provider
            ? `Paste the prompt in the ${agentName(run.provider)} tab. ${pasteHint(run.tabName, "prompt")}`
            : pasteHint(run?.tabName))
        );
      }
      return task().note || (quiet() ? "" : "Needs you");
    }
    const note = task().note ?? "";
    const stopped = "Stopped by the coordinator";
    if (note === nextAction()?.text)
      return lastFinished()?.stoppedBy ? stopped : "";
    // A reported task keeps its note when its worker is stopped.
    if (!lastFinished()?.stoppedBy || note.includes(stopped)) return note;
    return note ? `${note}. ${stopped}` : stopped;
  };
  const reach = () => {
    const source = newest() ?? lastFinished();
    return source && reachNotice(source.reach, source.provider ? agentName(source.provider) : source.tabName);
  };
  const cancelBlocked = () => {
    const run = liveRun();
    if (!run || run.free || canStopRun(run) || takenOver()) return undefined;
    return "Stop permission needed";
  };
  const [ask, setAsk] = createSignal<{ kind: "stop" | "keep"; run: Run }>();
  createEffect(ask, (pending) => {
    props.onConfirmOpen?.(!!pending);
    if (pending)
      rowRef
        ?.querySelector<HTMLButtonElement>("[data-back]")
        ?.focus({ preventScroll: true });
  });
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
    return run?.canSend && !run.settled && !run.byHand ? run : undefined;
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
  const stopTarget = () => {
    const pending = session.confirmStop();
    if (!pending) return undefined;
    return task().runs?.includes(pending.runId) && session.runs().some(run => run.runId === pending.runId)
      ? pending
      : undefined;
  };

  function pickStatus(status: TaskStatus) {
    const current = task();
    if (status === current.status) return;
    const run = liveRun();
    if (status === "canceled" && run && !run.free) {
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
  function move(kind: "takeover" | "returnRun" | "markReported", run: Run) {
    void session.act({ kind, runId: run.runId, revision: run.revision });
  }
  function rowData(): TaskRowData {
    const run = newest();
    const item = run ?? lastFinished();
    return {
      kind: run ? "run" : "finished",
      id: run?.runId ?? lastFinished()?.id ?? `task-${task().id}`,
      title: task().title,
      tabName: item?.tabName ?? "worker-1",
      provider: item?.provider,
      model: item?.model,
      role: item?.role,
      state: run?.status ?? lastFinished()?.state ?? task().status,
      task: task().id,
      run,
    };
  }
  const openTabId = () => liveRun()?.tabId ?? newest()?.tabId ?? lastFinished()?.tabId;
  const canContinue = () => {
    if (!props.onContinue || liveRun()) return false;
    const draft = session.continuing();
    const retry = draft?.row === `task:${task().id}` && draft.member.retryOf;
    if (retry && (!newest()?.canRetry || newest()?.runId !== retry)) return false;
    return canFollowUp(newest(), lastFinished()?.state);
  }
  const continueLabel = () => {
    if (newest()?.canRetry) return "Retry in existing tab";
    const name = task().reuse?.name;
    return name ? `Continue with ${name}` : "Continue with a new worker";
  };
  /** The one thing to do for a task that waits for the person and asks nothing. */
  const openChat = useContext(OpenCoordinator);
  const nextStep = (): Step | undefined => {
    const { status, reason, reuse } = task();
    if ((status !== "waiting" && status !== "needs_you") || reason || asking() || newest()?.canReport) return;
    if (newest()?.recipient === "coordinator") return;
    if (canContinue()) {
      const run = () => props.onContinue?.(rowData());
      if (newest()?.canRetry) return { label: "Retry", name: continueLabel(), run };
      const why = reuse ? `With ${reuse.name} · idle` : "With a new worker · no idle worker";
      return { label: "Continue", name: continueLabel(), why, run };
    }
    const chat = openChat();
    return openTab(openTabId()) ?? (chat && { label: "Open Coordinator", run: chat });
  };
  const openTab = (tab: number | undefined, why?: string): Step | undefined =>
    tab === undefined ? undefined : { label: "Open tab", why, run: () => session.focus(tab) };
  /** A worker the person gave its prompt may never report, so the person can. */
  const byHand = () => {
    const run = newest();
    return !closed() && run && (run.byHand || run.canReport) && run.status !== "waiting_paste" ? run : undefined;
  };
  /** The card's one action. Every other control is in More. */
  const step = createMemo((): Step | undefined => {
    const { review } = props;
    const run = newest();
    if (waiting(task()) || task().snoozedUntil || session.continuing()?.row === `task:${task().id}`) return;
    if (review?.ask) return {
      label: review.label ?? "Review", name: review.name ?? "Review with Coordinator", busy: review.busy, run: review.ask,
    };
    if (startReason(run, task())) return openTab(run?.tabId);
    if (run && waitingBrief()) {
      if (!run.brief || run.tabId === undefined) return openTab(run.tabId);
      // An open card has the prompt with its own copy button.
      return props.opened ? undefined : {
        label: "Copy prompt", name: "Copy prompt and open tab", run: () => copyBrief(run, session.focus, setNotCopied),
      };
    }
    if (quiet()) return openTab(run?.tabId, "No recent terminal output");
    const next = (review ? undefined : nextStep()) ?? openTab(nextAction()?.tab);
    if (next) return next;
    if (run && ((props.opened && !closed()) || byHand())) return openTab(run.tabId);
    return nextAction()?.review && !review && !props.opened ? { label: "View result", run: reviewResult } : undefined;
  });
  /** Why the card is here, the most telling reason first. Only an open card shows them all. */
  const reasons = createMemo(() => {
    if (waiting(task())) return [];
    const run = newest();
    const held = props.review?.note;
    const note = held && awaitingReview(task()) ? "" : noteText();
    const failed = accent() === "failed";
    const ask = props.asked;
    const hand = byHand()?.canReport && !props.review &&
      `${run?.provider ? agentName(run.provider) : "This agent"} may not report by itself. When it is finished, choose Mark as reported in More.`;
    const next = nextAction()?.text;
    const update = props.opened && next === "Waiting for worker" && !run?.report && run?.updatedAt;
    if (update) return [`Last update ${formatTaskTime(update, now(), false)}`];
    const rest = held || step()?.why || (!props.review && nextStep()) || next === "Waiting for worker" ? "" : next;
    const until = task().snoozedUntil;
    const all = [
      until && `Snoozed until ${new Date(until).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })}`,
      startReason(run, task()),
      failed && note,
      ask && askNote(ask, session.runs().find((item) => item.runId === ask.run), now()),
      held, hand, note, taskEnded(task(), now()), step()?.why, rest,
    ];
    return [...new Set(all.filter((text): text is string => !!text))];
  });
  const canCancel = () => session.catalog()?.canSetStatus === true && !closed() && !cancelBlocked();
  /** Counts the asks, so that each one moves the focus again. */
  const [commenting, setCommenting] = createSignal(0);
  createEffect(() => props.opened, (opened) => { if (!opened) setCommenting(0); });
  const canComment = () => session.catalog()?.canSetStatus === true && !closed();
  /** `days` from now at nine, or nothing to end it. */
  function snooze(days?: number) {
    const until = days ? new Date() : undefined;
    until?.setDate(until.getDate() + days!);
    void session.act({
      kind: "snoozeTask", task: task().id, revision: task().revision, until: until?.setHours(9, 0, 0, 0) ?? null,
    });
  }
  function comment() {
    props.onOpen?.();
    setCommenting((count) => count + 1);
  }
  const hasActions = () =>
    canComment() ||
    canCancel() ||
    showsResult() ||
    openTabId() !== undefined ||
    !!stopRun() ||
    !!newest()?.canTakeover ||
    !!newest()?.canReturn ||
    !!newest()?.canReport ||
    canContinue();
  const reportText = () => newest()?.report ?? lastFinished()?.report;
  const result = createMemo(() => props.opened &&
    taskResult(attempts(), !!liveRun(), [asking()?.report, waiting(task()) ? task().note : "", ...reasons()]) || undefined);
  const earlier = () => attempts().history.filter((item) => item.id !== result()?.item.id);
  const artifactPath = () => newest()?.artifact ?? lastFinished()?.artifact;
  const showViewResult = () => {
    const run = newest();
    if (run)
      return (!liveRun() || !!run.complete) && (!!run.report || !!run.artifact);
    const ended = lastFinished();
    return !!ended && (!!ended.report || !!ended.artifact);
  };

  const showsResult = () => !props.opened && showViewResult() && step()?.label !== "View result";
  function reviewResult() {
    props.onOpen?.();
  }

  const checkoutWarning = () => {
    const value = checkout();
    return !!(value?.dirty || value?.lowDisk || value?.history?.length);
  };
  // A title or reason that does not fit is only whole in the open card.
  const [cut, setCut] = createSignal(false);
  const measure = () => {
    if (props.opened || !rowRef) return;
    setCut([...rowRef.querySelectorAll("[data-task-title], [data-task-note] > .truncate")]
      .some((el) => el.scrollHeight > el.clientHeight + 1 || el.scrollWidth > el.clientWidth + 1));
  };
  createEffect(() => [title(), reasons()[0], step()?.label, pill(), props.opened], measure);
  onSettled(() => {
    if (!rowRef || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(rowRef);
    return () => observer.disconnect();
  });
  /** Whether the open card shows more than the closed one. Each part that only an open card has is listed here. */
  const hasDetail = createMemo(() => {
    const { doneMeans, links = [], decision, runs = [], activity = 0 } = task();
    const run = newest();
    const { current, history } = taskAttempts(runs, session.runs(), session.catalog()?.finished ?? [], true);
    return [
      cut(),
      // What the action is for is also in its tooltip and in More.
      reasons().filter((text) => text !== step()?.why && text !== nextAction()?.text).length > 1,
      doneMeans,
      links.length > mainLinks(links).length,
      checkoutLine() && !checkoutWarning(),
      !asking() && reportText(),
      run?.status === "waiting_paste" && run.brief,
      artifactPath(),
      run?.messages?.length,
      current && (current.conversation || current.retryOf || (current.run && current.updatedAt !== undefined)),
      decision?.answer,
      history.length,
      // Its first entry only says that it was added. Comments are entries too.
      activity > 1,
    ].some(Boolean);
  });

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
    commenting,
    canComment,
    comment,
    snooze,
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
    checkoutWarning,
    hasDetail,
    checkout,
    checkoutLine,
    accent,
    closed,
    provider: () => (newest() ?? lastFinished())?.provider,
    pill,
    continueLabel,
    reviewResult,
    showsResult,
    canCancel,
    step,
    reasons,
    writing,
    asking,
    notCopied,
    ask,
    confirmCancel,
    setAsk,
    stopTarget,
    result,
    earlier,
    now,
    waitingBrief,
    reach,
  };
}
