import { errorMessage } from "@/core/errorMessage";
import { keyedTopic } from "@/core/keyedTopic";
import { useTopic } from "@/core/state";
import { createEffect, createSignal, onSettled, untrack } from "solid-js";
import { sessionKey, continues, groupVersion, groupStore, setGroupVersion, seenGroups, staleSeen, mergeCatalog, flights } from "./workerSessionModel";
import type { WorkerSessionProps, WorkerResult, Run, Team, Continuing, GroupReview, Member } from "./workerSessionModel";

export function createWorkerSessionState(props: WorkerSessionProps, syncHeldGroup: (result: WorkerResult) => void) {
  const scope = untrack(() => ({
    spaceId: props.spaceId,
    activationEpoch: props.activationEpoch,
    bootId: props.bootId,
  }));
  const key = sessionKey(scope);
  // Also used to withdraw a review while the panel closes.
  const send = untrack(() => props.send);
  const [runs, setRuns] = untrack(() => props.snapshot?.runs) ?? createSignal<Run[]>([]);
  const [confirmStop, setConfirmStop] = createSignal<{
    runId: string;
    tabName: string;
    provider?: string;
    revision: number;
  }>();
  const [busy, setBusy] = createSignal(false);
  const [config, setConfig] = createSignal<Team>();
  const [catalog, setCatalog] = untrack(() => props.snapshot?.catalog) ?? createSignal<WorkerResult>();
  const [error, setError] = createSignal("");
  const [continuing, showContinuing] = createSignal(continues.get(key));
  const setContinuing = (next: Continuing | undefined) => {
    if (next) continues.set(key, next);
    else continues.delete(key);
    showContinuing(next);
  };
  const group = () => {
    groupVersion();
    return groupStore.get(key);
  };
  const setGroup = (
    next:
      | GroupReview
      | undefined
      | ((previous: GroupReview | undefined) => GroupReview | undefined),
  ) => {
    const previous = groupStore.get(key);
    const value = typeof next === "function" ? next(previous) : next;
    if (value) groupStore.set(key, value);
    else groupStore.delete(key);
    setGroupVersion((n) => n + 1);
  };
  const seenKey = (ids: string[]) => `${key}\u0001${ids.join("\u0000")}`;
  function shownFor(ids: string[], members: Member[]) {
    const k = seenKey(ids);
    const keptShown = seenGroups.get(k);
    if (keptShown) return keptShown;
    const copy = members.map((member) => ({ ...member }));
    seenGroups.set(k, copy);
    return copy;
  }
  function setShown(ids: string[], members: Member[]) {
    seenGroups.set(
      seenKey(ids),
      members.map((member) => ({ ...member })),
    );
  }
  function refreshShown(ids: string[]) {
    staleSeen.add(seenKey(ids));
  }
  function forgetShown(ids: string[]) {
    seenGroups.delete(seenKey(ids));
  }
  let startKey = "";
  let startRequestId = "";
  let generation = 0;
  // Solid may batch two clicks before the disabled state is committed.
  let pending: string | undefined;
  let alive = true;
  let listing = false;
  let listNeeded = false;
  /** Shown while the host could not be reached for the list. */
  let unreached: string | undefined;
  let listed = 0;

  function applyResult(result: WorkerResult) {
    if (result.runs) setRuns(result.runs);
    setCatalog((previous) => mergeCatalog(previous, result));
  }

  /** Reads the list when nothing else is in flight; later calls join into one. */
  async function relist() {
    if (!alive || pending || listing || !listNeeded) return;
    listNeeded = false;
    listing = true;
    const current = generation;
    const seen = listed;
    try {
      const result = await send({ ...scope, kind: "list" });
      if (unreached && untrack(error) === unreached) setError("");
      unreached = undefined;
      if (current === generation) showList(result);
      // An action overtook this reply, and it did not list by itself.
      else if (seen === listed) listNeeded = true;
    } catch (e) {
      // An error during a review would offer to drop the approval.
      if (current === generation && !group()) setError(errorMessage(e));
      // No answer, unlike a refusal ({ code }): the change that asked for this
      // list is not announced again, so ask again.
      if (e instanceof Error) {
        unreached = errorMessage(e);
        setTimeout(() => {
          listNeeded = true;
          void relist();
        }, 2000);
      }
    } finally {
      listing = false;
      void relist();
    }
  }
  function showList(result: WorkerResult) {
    listed++;
    if (staleSeen.size) {
      for (const stale of staleSeen) seenGroups.delete(stale);
      staleSeen.clear();
    }
    setRuns(result.runs ?? []);
    setCatalog(result);
    if (result.team) setConfig(result.team);
    // Drop questions about something that has changed or gone meanwhile.
    setConfirmStop((stop) =>
      (result.runs ?? []).some(
        (r) => r.runId === stop?.runId && r.revision === stop.revision,
      )
        ? stop
        : undefined,
    );
    syncHeldGroup(result);
  }
  const workspaceTopic = useTopic("workspace") as {
    value?: {
      spaces?: {
        id?: string;
        orchestration?: { enabled?: boolean };
      }[];
    };
  };
  const spaceOn = () => {
    if (props.enabled !== undefined) return props.enabled;
    const space = workspaceTopic.value?.spaces?.find(
      (item) => item.id === scope.spaceId,
    );
    return space?.orchestration?.enabled ?? true;
  };
  const topic = keyedTopic(
    () => (spaceOn() ? `workers:${scope.spaceId}` : null),
    (name) =>
      useTopic(name) as {
        value?: { activationEpoch: number; revision: number };
      },
  );
  const revision = () => {
    const value = topic()?.value;
    return value?.activationEpoch === scope.activationEpoch
      ? value.revision
      : undefined;
  };
  // The first list covers a revision that is already known here.
  let seenRevision = untrack(revision);
  createEffect(revision, (next) => {
    if (next === undefined) {
      seenRevision = undefined;
      return;
    }
    if (next === seenRevision) return;
    seenRevision = next;
    listNeeded = true;
    void relist();
  });
  onSettled(() => {
    if (props.enabled === false) return;
    listNeeded = true;
    const flight = flights.get(key);
    if (flight) {
      // A panel that closed during a start has not finished it yet.
      pending = "approve";
      setBusy(true);
      void flight.then(() => {
        if (!alive) return;
        showContinuing(continues.get(key));
        pending = undefined;
        setBusy(false);
        void relist();
      });
    }
    void relist();
    return () => {
      alive = false;
      generation++;
    };
  });
  return {
    send,
    scope,
    group,
    forgetShown,
    setGroup,
    key,
    get pending() { return pending; },
    set pending(value: typeof pending) { pending = value; },
    setConfirmStop,
    get generation() { return generation; },
    set generation(value: typeof generation) { generation = value; },
    setBusy,
    setError,
    get listNeeded() { return listNeeded; },
    set listNeeded(value: typeof listNeeded) { listNeeded = value; },
    get listed() { return listed; },
    set listed(value: typeof listed) { listed = value; },
    showList,
    applyResult,
    get startKey() { return startKey; },
    set startKey(value: typeof startKey) { startKey = value; },
    get startRequestId() { return startRequestId; },
    set startRequestId(value: typeof startRequestId) { startRequestId = value; },
    setCatalog,
    relist,
    continuing,
    setContinuing,
    confirmStop,
    runs,
    get alive() { return alive; },
    set alive(value: typeof alive) { alive = value; },
    setRuns,
    catalog,
    refreshShown,
    setShown,
    setConfig,
    busy,
    config,
    error,
    shownFor,
  };
}
