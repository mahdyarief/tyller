import {
  approveGroup,
  errorText,
  newRequestId,
  withoutShown,
} from "./approveGroup";
import type { createWorkerSessionState } from "./workerSessionState";
import type { createWorkerRequests } from "./workerRequests";
import { flights } from "./workerSessionModel";
import type { Member, GroupReview, Team } from "./workerSessionModel";

export function createProposalActions(session: ReturnType<typeof createWorkerSessionState>, requests: ReturnType<typeof createWorkerRequests>) {
  const { setConfirmStop, setBusy, setError, group, setGroup, send, scope, applyResult, setRuns, forgetShown, setCatalog, refreshShown, setShown, relist, key, catalog, setConfig } = session;
  const { withdraw } = requests;
  async function approveProposals(
    ids: string[],
    shown: Member[],
    allow: boolean,
  ) {
    if (session.pending) return;
    session.pending = "approveGroup";
    setConfirmStop(undefined);
    const current = ++session.generation;
    setBusy(true);
    setError("");
    const existing = group();
    // A failed start is reviewed again; its approval is used up.
    const same =
      !!existing &&
      existing.ids.length === ids.length &&
      existing.ids.every((id, i) => id === ids[i]);
    const fresh = !same || existing.failed;
    const requestId = (!fresh && existing.requestId) || newRequestId();
    let state: GroupReview = same
      ? {
          ...existing,
          requestId,
          approvalId: fresh ? undefined : existing.approvalId,
          failed: false,
        }
      : { ids, shown, requestId };
    setGroup(state);
    const work = (async () => {
      try {
        const outcome = await approveGroup({
          send,
          scope,
          ids,
          shown: state.shown,
          requestId,
          approvalId: state.approvalId,
          claimed: state.claimed,
          allow: allow && !state.claimed && !state.approvalId,
          isCurrent: () => current === session.generation,
          onDraft: (members) => {
            state = { ...state, claimed: members };
            setGroup(state);
          },
          onAllow: (result) => {
            if (current === session.generation) applyResult(result);
          },
          onReserved: (result, reqId, appId) => {
            state = {
              ...state,
              requestId: reqId,
              approvalId: appId,
              failed: false,
              claimed: state.claimed ?? result.members?.map(withoutShown),
            };
            if (current === session.generation) {
              setGroup(state);
              if (result.runs) setRuns(result.runs);
            }
          },
          withdraw: (reqId, appId) => void withdraw(reqId, appId),
        });
        if (outcome.outcome === "approved") {
          forgetShown(ids);
          setGroup(undefined);
          if (current !== session.generation) return;
          setCatalog(
            (c) =>
              c && {
                ...c,
                proposals: c.proposals?.filter((p) => !ids.includes(p.id)),
              },
          );
          applyResult(outcome.result);
          return;
        }
        if (outcome.outcome === "stale") {
          // The review was withdrawn; the claimed workers stay here.
          setGroup(outcome.claimed && { ids, shown, claimed: outcome.claimed });
          return;
        }
        if (outcome.outcome === "stale_context") {
          refreshShown(ids);
          setGroup(undefined);
          session.listNeeded = true;
          return;
        }
        state = {
          ...state,
          shown: outcome.members,
          changed: true,
          failed: false,
          requestId: outcome.requestId,
          approvalId: outcome.approvalId,
        };
        if (current !== session.generation) return;
        setShown(ids, outcome.members);
        setGroup(state);
        if (outcome.result.runs) setRuns(outcome.result.runs);
      } catch (e) {
        setError(errorText(e));
        if (state.claimed && !state.approvalId) {
          // Reserve failed after the claim: hold the workers for another try.
          setGroup(state);
        } else if (state.approvalId) {
          // A partial launch may have escaped; read runs once, never retry it.
          state = { ...state, failed: true };
          setGroup(state);
          session.listNeeded = true;
        } else {
          // Nothing was claimed here, so the group may be gone.
          forgetShown(ids);
          setGroup(undefined);
          session.listNeeded = true;
        }
      } finally {
        session.pending = undefined;
        setBusy(false);
        if (session.alive) void relist();
      }
    })();
    flights.set(key, work);
    await work;
    if (flights.get(key) === work) flights.delete(key);
  }
  async function loadConfig() {
    if (!catalog()?.canManage) return;
    try {
      const result = await send({ ...scope, kind: "settings" });
      if (result.team) setConfig(result.team);
    } catch (e) {
      setError(errorText(e));
    }
  }
  /** Reads the stored team first, so everything not patched goes back as is. */
  async function saveTeam(patch: (team: Team) => Team) {
    if (session.pending) return;
    session.pending = "saveSettings";
    setBusy(true);
    setError("");
    try {
      const { team } = await send({ ...scope, kind: "settings" });
      if (!team) throw new Error("Cannot read team settings");
      const result = await send({
        ...scope,
        kind: "saveSettings",
        team: patch(team),
      });
      setConfig(result.team);
      applyResult(result);
      session.listNeeded = true;
    } catch (e) {
      setError(errorText(e));
    } finally {
      session.pending = undefined;
      setBusy(false);
      if (session.alive) void relist();
    }
  }
  return {
    approveProposals,
    saveTeam,
    loadConfig,
  };
}
