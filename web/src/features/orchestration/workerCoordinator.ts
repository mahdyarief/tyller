import { untrack } from "solid-js";
import { errorText, newRequestId, withoutShown } from "./approveGroup";
import { flights, mergeCatalog } from "./workerSessionModel";
import type { WorkerSessionProps, Member, WorkerResult, TaskStatus } from "./workerSessionModel";
import type { createWorkerSessionState } from "./workerSessionState";
import type { createWorkerRequests } from "./workerRequests";

export function createCoordinatorActions(props: WorkerSessionProps, state: ReturnType<typeof createWorkerSessionState>, requests: ReturnType<typeof createWorkerRequests>) {
  const { continuing, setContinuing, setConfirmStop, setBusy, setError, send, scope, applyResult, relist, key, confirmStop, runs, setRuns, catalog, setCatalog, group } = state;
  const { withdraw, act, dropGroup } = requests;
  function openContinue(row: string, member: Member) {
    if (state.pending || continuing()?.row === row) return;
    setContinuing({ row, member, text: "" });
  }
  function typeContinue(text: string) {
    const held = continuing();
    if (held) setContinuing({ ...held, text });
  }
  /** The person's Start approves this one worker: review, then approve. */
  async function startContinue() {
    const held = continuing();
    if (state.pending || !held?.text.trim()) return;
    state.pending = "approve";
    setConfirmStop(undefined);
    const current = ++state.generation;
    setBusy(true);
    setError("");
    setContinuing({ ...held, error: undefined });
    const requestId = newRequestId();
    const members = [withoutShown({ ...held.member, brief: held.text })];
    const work = (async () => {
      let approvalId: string | undefined;
      try {
        const reserved = await send({
          ...scope,
          kind: "reserve",
          requestId,
          members,
        });
        approvalId = reserved.approvalId;
        if (!approvalId) throw new Error("No approval returned");
        // The panel closed meanwhile: start nothing, keep the text.
        if (current !== state.generation) {
          void withdraw(requestId, approvalId);
          return;
        }
        const started = await send({
          ...scope,
          kind: "approve",
          requestId,
          approvalId,
          members,
        });
        setContinuing(undefined);
        if (current === state.generation) applyResult(started);
      } catch (e) {
        void withdraw(requestId, approvalId);
        setContinuing({ ...held, error: errorText(e) });
      } finally {
        // A partial launch may have escaped, so read the runs again.
        state.listNeeded = true;
        state.pending = undefined;
        setBusy(false);
        void relist();
      }
    })();
    flights.set(key, work);
    await work;
    if (flights.get(key) === work) flights.delete(key);
  }
  function confirmStopRun() {
    const pendingStop = confirmStop();
    if (!pendingStop) return;
    setConfirmStop(undefined);
    const run = runs().find((r) => r.runId === pendingStop.runId);
    if (!run || !run.canStop || run.revision !== pendingStop.revision) return;
    void act({
      kind: "stopRun",
      runId: run.runId,
      revision: run.revision,
    });
  }
  function startCoordinator(provider: string, command: string, resume = false) {
    const nextKey = `${provider}\u0000${command}\u0000${resume ? "1" : "0"}`;
    if (state.startKey !== nextKey) {
      state.startKey = nextKey;
      state.startRequestId = newRequestId();
    }
    return act({
      kind: "startCoordinator",
      requestId: state.startRequestId,
      provider,
      command,
      resume,
    });
  }
  function adopt(pane: number) {
    return act({ kind: "bindCoordinator", pane, enable: true });
  }
  async function stopCoordinator(tabId: number) {
    await act({ kind: "stopCoordinator", tabId });
  }
  async function replaceCoordinator(
    tabId: number,
    provider: string,
    command: string,
  ) {
    if (state.pending) return;
    state.pending = "replaceCoordinator";
    const current = ++state.generation;
    setBusy(true);
    setError("");
    try {
      const stopped = await send({ ...scope, kind: "stopCoordinator", tabId });
      if (current !== state.generation) return;
      applyResult(stopped);
      const requestId = newRequestId();
      state.startKey = "";
      state.startRequestId = "";
      const started = await send({
        ...scope,
        kind: "startCoordinator",
        requestId,
        provider,
        command,
        resume: false,
      });
      if (current !== state.generation) return;
      applyResult(started);
      if (started.tabId !== undefined) props.focus?.(started.tabId);
      state.listNeeded = true;
    } catch (e) {
      if (current === state.generation) setError(errorText(e));
    } finally {
      state.pending = undefined;
      setBusy(false);
      if (state.alive) void relist();
    }
  }
  async function changeApproval(mode: "ask" | "always") {
    if (state.pending) return;
    state.pending = "setApproval";
    const current = ++state.generation;
    setBusy(true);
    try {
      let result: WorkerResult | undefined;
      if (props.setApprovalMode) {
        await props.setApprovalMode(mode);
      } else {
        result = await send({ ...scope, kind: "setApproval", mode });
      }
      if (current !== state.generation) return;
      if (result?.runs) setRuns(result.runs);
      const next = mergeCatalog(catalog(), result ?? {});
      next.approval = result?.approval ?? mode;
      if (mode === "always") next.allowed = result?.allowed;
      setCatalog(next);
    } finally {
      state.pending = undefined;
      setBusy(false);
    }
  }
  function declineProposals(ids: string[]) {
    // Claimed workers are only held here; the host has nothing to decline.
    if (untrack(group)?.claimed) {
      if (state.pending) return;
      dropGroup();
      setError("");
      state.listNeeded = true;
      return relist();
    }
    return act({ kind: "declineProposals", ids });
  }
  function clearTasks() {
    return act({ kind: "clearTasks" });
  }
  function setTaskStatus(
    task: number,
    revision: number,
    status: TaskStatus,
    stopWorker?: boolean,
  ) {
    return act({
      kind: "setTaskStatus",
      task,
      revision,
      status,
      ...(stopWorker ? { stopWorker: true } : {}),
    });
  }
  function endAllow() {
    return act({ kind: "endAllow" });
  }
  return {
    openContinue,
    typeContinue,
    startContinue,
    confirmStopRun,
    startCoordinator,
    adopt,
    stopCoordinator,
    replaceCoordinator,
    changeApproval,
    declineProposals,
    clearTasks,
    setTaskStatus,
    endAllow,
  };
}
