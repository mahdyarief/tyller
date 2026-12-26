import { untrack } from "solid-js";
import { errorText } from "./approveGroup";
import { groupStore, seenGroups, staleSeen } from "./workerSessionModel";
import type { WorkerSessionProps, WorkerResult, Request } from "./workerSessionModel";
import type { createWorkerSessionState } from "./workerSessionState";

export function createWorkerRequests(props: WorkerSessionProps, state: ReturnType<typeof createWorkerSessionState>) {
  const { send, scope, group, forgetShown, setGroup, key, setConfirmStop, setBusy, setError, showList, applyResult, setCatalog, relist } = state;
  /** Frees the reserved slots; if this fails the review simply expires. */
  async function withdraw(requestId: string, approvalId?: string) {
    if (!approvalId) return;
    try {
      await send({ ...scope, kind: "cancel", requestId, approvalId });
    } catch {}
  }
  function dropGroup() {
    const held = untrack(group);
    if (!held) return;
    if (!held.failed && held.requestId)
      void withdraw(held.requestId, held.approvalId);
    forgetShown(held.ids);
    setGroup(undefined);
  }
  /** Drops a held group that the host offers again. */
  function syncHeldGroup(result: WorkerResult) {
    const held = untrack(group);
    if (held && result.proposals?.some((item) => held.ids.includes(item.id)))
      dropGroup();
  }
  /**
   * Space switch: leave nothing behind for the old key, except workers that
   * were claimed and not started. The host no longer lists those.
   */
  function clearGroup() {
    const held = groupStore.get(key);
    if (held && state.pending !== "approveGroup") {
      if (held.requestId) void withdraw(held.requestId, held.approvalId);
      forgetShown(held.ids);
      setGroup(
        held.claimed && {
          ids: held.ids,
          shown: held.shown,
          claimed: held.claimed,
        },
      );
    }
    const prefix = `${key}\u0001`;
    for (const seen of [...seenGroups.keys()])
      if (seen.startsWith(prefix)) seenGroups.delete(seen);
    for (const stale of [...staleSeen])
      if (stale.startsWith(prefix)) staleSeen.delete(stale);
  }
  async function act(request: Request) {
    if (state.pending) return;
    return perform(request);
  }
  async function perform(request: Request) {
    state.pending = request.kind;
    setConfirmStop(undefined);
    const current = ++state.generation;
    setBusy(true);
    setError("");
    if (request.kind === "list") {
      // Sent now, so it covers every earlier change and any overtaken list.
      state.listNeeded = false;
      state.listed++;
    }
    try {
      const result = await send({ ...scope, ...request });
      if (current !== state.generation) return;
      if (request.kind === "list") showList(result);
      else applyResult(result);
      if (
        request.kind === "bindCoordinator" ||
        request.kind === "setTaskStatus" ||
        request.kind === "decideStop" ||
        request.kind === "startCoordinator" ||
        request.kind === "stopCoordinator" ||
        request.kind === "declineProposals" ||
        request.kind === "clearTasks" ||
        request.kind === "endAllow"
      )
        state.listNeeded = true;
      if (request.kind === "bindCoordinator" && request.enable) {
        if (
          result.startText !== undefined &&
          result.tabId !== undefined &&
          props.insert
        )
          props.insert(result.tabId, result.startText);
      }
      if (request.kind === "startCoordinator") {
        state.startKey = "";
        state.startRequestId = "";
        if (result.tabId !== undefined) props.focus?.(result.tabId);
      }
      if (request.kind === "declineProposals") {
        const ids = request.ids;
        setCatalog(
          (c) =>
            c && {
              ...c,
              proposals: c.proposals?.filter((p) => !ids.includes(p.id)),
            },
        );
        forgetShown(ids);
        setGroup((g) =>
          g && g.ids.every((id) => ids.includes(id)) ? undefined : g,
        );
      }
      if (request.kind === "clearTasks") {
        setCatalog((c) => c && { ...c, finished: result.finished ?? [] });
      }
      if (request.kind === "endAllow") {
        setCatalog((c) => c && { ...c, allowed: result.allowed });
      }
    } catch (e) {
      if (current !== state.generation) return;
      setError(errorText(e));
      if (request.kind === "setTaskStatus") state.listNeeded = true;
      if (request.kind === "declineProposals") {
        const held = untrack(group);
        if (!held?.claimed && !held?.approvalId) {
          setGroup(undefined);
          state.listNeeded = true;
        }
      }
    } finally {
      state.pending = undefined;
      setBusy(false);
      void relist();
    }
  }
  return {
    syncHeldGroup,
    withdraw,
    act,
    dropGroup,
    clearGroup,
  };
}
