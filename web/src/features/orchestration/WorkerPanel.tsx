import { errorMessage } from "@/core/errorMessage";
import { keyedTopic } from "@/core/keyedTopic";
import { useTopic } from "@/core/state";
import { Button } from "@/ui/button";
import { createEffect, createSignal, onSettled, Show, untrack } from "solid-js";
import {
  approveGroup,
  errorText,
  newRequestId,
  withoutShown,
} from "./approveGroup";
import ApprovalBar from "./ApprovalBar";
import CoordinatorPage from "./CoordinatorPage";
import type { RulesPlace } from "./rules";
import type { StopRequest } from "./StopRequests";
import type { WorkerEnd } from "@/features/terminal/EndedTerminal";
import TasksPage from "./TasksPage";
import SessionsPage from "./SessionsPage";

export type { StopRequest };

/** The stored team file. The panel changes only mcp and coordinator. */
export type Team = {
  revision: number;
  instructions: string;
  skills: { id: string; text: string }[];
  shared: string[];
  roles: {
    id: string;
    provider: string;
    instructions: string;
    skills: string[];
  }[];
  mcp: boolean;
  models?: { provider: string; model: string }[];
  coordinator?: {
    provider?: string;
    model?: string;
    instructions?: string;
  };
  approval?: "ask" | "always";
};

export type Member = {
  provider: string;
  // Host to panel only: the resolved command, never sent back.
  command?: string;
  // Host to panel only: whether a follow-up continues the old conversation,
  // and the name of the worker that had it.
  conversation?: "continues" | "new";
  previous?: string | null;
  /** The next task goes on in the tab of `previous`. */
  sameTab?: boolean;
  // The run this task follows up, kept for the host.
  origin?: string;
  model?: string;
  title?: string;
  tabName: string;
  brief: string;
  role?: string;
  skills?: string[];
  taskSkills?: string[];
  tools?: boolean;
  task?: number;
};
type Request =
  | { kind: "reserve"; requestId: string; members: Member[] }
  | {
      kind: "approve";
      members: Member[];
      requestId: string;
      approvalId: string;
    }
  | { kind: "cancel"; requestId: string; approvalId: string }
  | { kind: "takeover"; runId: string; revision: number }
  | { kind: "returnRun"; runId: string; revision: number }
  | { kind: "stopRun"; runId: string; revision: number }
  | {
      kind: "sendMessage";
      runId: string;
      revision: number;
      requestId: string;
      message: string;
    }
  | {
      kind: "resolveArtifact";
      runId: string;
      revision: number;
      artifact: string;
    }
  | { kind: "settings" }
  | { kind: "saveSettings"; team: Team }
  | { kind: "bindCoordinator"; pane: number | null; enable?: boolean }
  | { kind: "claimProposals"; ids: string[] }
  | { kind: "decideStop"; id: string; allow: boolean }
  | { kind: "list" }
  | {
      kind: "startCoordinator";
      requestId: string;
      provider: string;
      command: string;
      resume: boolean;
    }
  | { kind: "stopCoordinator"; tabId: number }
  | { kind: "declineProposals"; ids: string[] }
  | { kind: "clearTasks" }
  | {
      kind: "setTaskStatus";
      task: number;
      revision: number;
      status: TaskStatus;
      stopWorker?: boolean;
    }
  | {
      kind: "allowSession";
      ids: string[];
      commands: string[];
      atOnce: number;
      total: number;
    }
  | { kind: "endAllow" }
  | { kind: "setApproval"; mode: "ask" | "always" };
export type Reach = "connected" | "waiting" | "missing" | "stopped_early";
export type WorkerRequest = Request & {
  spaceId: string;
  activationEpoch: number;
  bootId: string;
};
export type PasteState =
  | "typing"
  | "not_ready"
  | "question"
  | "typed"
  | "pasted";
export type Run = {
  runId: string;
  tabName: string;
  status: string;
  pasteState?: PasteState;
  title?: string;
  brief?: string;
  revision: number;
  canTakeover: boolean;
  canReturn?: boolean;
  tabId?: number;
  report?: string;
  artifact?: string;
  provider?: string;
  model?: string;
  complete?: boolean;
  /** Done, still open, and ready for its next task. */
  free?: boolean;
  canStop?: boolean;
  role?: string | null;
  canSend?: boolean;
  /** Freebuff: only a person writes to it, in its own tab. */
  byHand?: boolean;
  startedAt?: number;
  updatedAt?: number;
  child?: boolean;
  reach?: Reach;
  messages?: WorkerMessage[];
};
export type TaskStatus =
  | "planned"
  | "in_progress"
  | "waiting"
  | "needs_you"
  | "done"
  | "canceled";
export type TaskReason = "approval" | "question" | "stop" | "brief";
export type TaskItem = {
  id: number;
  title: string;
  status: TaskStatus;
  stored?: TaskStatus;
  note?: string;
  setBy?: string;
  revision: number;
  runs?: string[];
  reason?: TaskReason;
  createdAt?: number;
  updatedAt?: number;
};
export type WorkerMessage = {
  sender: string;
  text: string;
  artifact?: string;
};
export type FinishedTask = {
  taskId: string;
  title?: string;
  tabName?: string;
  provider?: string;
  model?: string;
  role?: string;
  state: string;
  report?: string;
  artifact?: string;
  startedAt?: number;
  endedAt?: number;
  reach?: Reach;
  /** Only told for a stop by the coordinator. */
  stoppedBy?: "coordinator";
};
export type CoordinatorState = {
  state: "running" | "ended";
  tabId?: number;
  pane?: number;
  name?: string;
  provider?: string;
  model?: string;
  startedAt?: number;
  byHand?: boolean;
  canStop?: boolean;
  canResume?: boolean;
  paste?: string;
  pasteState?: PasteState;
  reach?: Reach;
};
export type Allowed = {
  atOnce: number;
  total: number;
  used: number;
  providers: string[];
};
export type DetectedAgent = {
  tabId: number;
  pane: number;
  title?: string;
  name: string;
  status?: string;
  provider?: string;
};
export type WorkerResult = {
  approvalId?: string;
  runs?: Run[];
  briefs?: string[];
  team?: Team;
  canManage?: boolean;
  mcp?: boolean;
  coordinator?: number;
  coordinatorName?: string;
  stops?: StopRequest[];
  proposals?: { id: string; member: Member }[];
  members?: Member[];
  path?: string;
  finished?: FinishedTask[];
  ended?: WorkerEnd[];
  tasks?: TaskItem[];
  canSetStatus?: boolean;
  canClear?: boolean;
  canStart?: boolean;
  lastProvider?: string;
  /** Per agent id, the options Tyller adds to its command. */
  added?: Record<string, string>;
  /** The agent ids that will ask whether to trust this Space: it holds the home folder. */
  trustAsked?: string[];
  coordinatorState?: CoordinatorState;
  approval?: "ask" | "always";
  canSetApproval?: boolean;
  allowed?: Allowed;
  canAllow?: boolean;
  tabId?: number;
  startText?: string;
};

export type WorkerSessionProps = {
  spaceId: string;
  name?: string;
  key?: string;
  activationEpoch: number;
  bootId: string;
  enabled?: boolean;
  send: (request: WorkerRequest) => Promise<WorkerResult>;
  focus?: (tabId: number) => void;
  close?: () => void;
  activePane?: number;
  worktreeRoot?: string;
  onOpenWorktree?: (path: string) => void;
  onOpenFile?: (path: string) => void;
  /** Where the rules file of this Space lives. */
  rules?: RulesPlace;
  insert?: (tabId: number, text: string) => void;
  agents?: DetectedAgent[];
  start?: (provider: string, command: string) => void | Promise<void>;
  adopt?: (tabId: number, pane: number) => void | Promise<void>;
  setApprovalMode?: (mode: "ask" | "always") => void | Promise<void>;
  /** A task to show opened, by its run; a new object asks again. */
  openRun?: { runId: string };
  /** The approval bar is at the foot of this panel, not below the terminal. */
  barInPanel?: boolean;
};

export type WorkerPanelProps = WorkerSessionProps & {
  name: string;
  focus: (tabId: number) => void;
  close: () => void;
};

export type GroupReview = {
  ids: string[];
  shown: Member[];
  claimed?: Member[];
  requestId?: string;
  approvalId?: string;
  changed?: boolean;
  failed?: boolean;
};

/** The open "What should it do next?" box. */
export type Continuing = {
  /** The row that holds the box. */
  row: string;
  member: Member;
  text: string;
  error?: string;
};

export const sessionKey = (
  p: Pick<WorkerSessionProps, "bootId" | "spaceId" | "activationEpoch">,
) => JSON.stringify([p.bootId, p.spaceId, p.activationEpoch]);
/** Text typed for a follow-up; it survives closing the panel. */
const continues = new Map<string, Continuing>();
/** Starts that still run after their panel has closed. */
const flights = new Map<string, Promise<void>>();
/** Shared review state; the bar and the panel see the same held group. */
const groupStore = new Map<string, GroupReview>();
const [groupVersion, setGroupVersion] = createSignal(0);
/** The Spaces whose approval bar the app shows now. */
const [bars, setBars] = createSignal<string[]>([]);
export { setBars };
/** What each group was first shown as, so a later list cannot change it silently. */
const seenGroups = new Map<string, Member[]>();
const staleSeen = new Set<string>();

function defined(result: WorkerResult): Partial<WorkerResult> {
  const kept: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(result)) {
    if (value !== undefined) kept[name] = value;
  }
  return kept as Partial<WorkerResult>;
}

function mergeCatalog(
  previous: WorkerResult | undefined,
  result: WorkerResult,
) {
  return { ...(previous ?? {}), ...defined(result) } as WorkerResult;
}

export default function WorkerPanel(props: WorkerPanelProps) {
  // A different workspace or activation invalidates the entire approval, including late replies.
  return (
    <Show keyed when={sessionKey(props)}>
      {(_key: string) => <Panel {...props} />}
    </Show>
  );
}

function Panel(props: WorkerPanelProps) {
  const session = createSession(props);
  const [showSessions, setShowSessions] = createSignal(false);
  createEffect(() => props.openRun, (run) => {
    if (run) setShowSessions(false);
  });
  const start = (provider: string, command: string) => {
    if (props.start) return props.start(provider, command);
    return session.startCoordinator(provider, command);
  };
  const adopt = (tabId: number, pane: number) => {
    if (props.adopt) return props.adopt(tabId, pane);
    return session.adopt(pane);
  };
  return (
    <aside
      aria-label="Agents"
      class="flex h-full w-full max-w-full min-w-0 flex-col gap-3 overflow-x-hidden overflow-y-auto border-l border-koma-border bg-koma-panel p-3 text-xs text-koma-fg"
    >
      <header class="flex min-w-0 items-center gap-2">
        <strong
          class="min-w-0 flex-1 truncate"
          title={`Agents · ${props.name}`}
        >
          Agents · {props.name}
        </strong>
        <Button size="sm" variant="ghost" onClick={props.close}>
          Close
        </Button>
      </header>
      <nav aria-label="Agents pages" class="flex gap-1">
        <Button
          size="sm"
          variant={showSessions() ? "ghost" : "secondary"}
          aria-pressed={showSessions() ? "false" : "true"}
          onClick={() => setShowSessions(false)}
        >
          Agents &amp; tasks
        </Button>
        <Button
          size="sm"
          variant={showSessions() ? "secondary" : "ghost"}
          aria-pressed={showSessions() ? "true" : "false"}
          onClick={() => setShowSessions(true)}
        >
          Sessions
        </Button>
      </nav>
      <div class={showSessions() ? "hidden" : "contents"}>
        <CoordinatorPage session={session} start={start} adopt={adopt} />
      </div>
      {/* Claimed workers wait only in this window, and the app may drop its bar. */}
      <Show when={session.group()?.claimed && !bars().includes(session.key)}>
        <ApprovalBar {...props} standIn />
      </Show>
      <div class={showSessions() ? "hidden" : "contents"}>
        <TasksPage session={session} />
      </div>
      <Show when={showSessions()}>
        <SessionsPage
          spaceId={props.spaceId}
          focus={(tabId) => {
            props.close();
            props.focus(tabId);
          }}
        />
      </Show>
      <Show when={session.error()}>
        <p role="alert" class="select-text break-words text-destructive">
          {errorText(session.error())}
        </p>
      </Show>
    </aside>
  );
}

export type WorkerSession = ReturnType<typeof createSession>;

export function createSession(props: WorkerSessionProps) {
  const scope = untrack(() => ({
    spaceId: props.spaceId,
    activationEpoch: props.activationEpoch,
    bootId: props.bootId,
  }));
  const key = sessionKey(scope);
  // Also used to withdraw a review while the panel closes.
  const send = untrack(() => props.send);
  const [runs, setRuns] = createSignal<Run[]>([]);
  const [confirmStop, setConfirmStop] = createSignal<{
    runId: string;
    tabName: string;
    provider?: string;
    revision: number;
  }>();
  const [busy, setBusy] = createSignal(false);
  const [config, setConfig] = createSignal<Team>();
  const [catalog, setCatalog] = createSignal<WorkerResult>();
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
    if (held && pending !== "approveGroup") {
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
    if (pending) return;
    return perform(request);
  }
  async function perform(request: Request) {
    pending = request.kind;
    setConfirmStop(undefined);
    const current = ++generation;
    setBusy(true);
    setError("");
    if (request.kind === "list") {
      // Sent now, so it covers every earlier change and any overtaken list.
      listNeeded = false;
      listed++;
    }
    try {
      const result = await send({ ...scope, ...request });
      if (current !== generation) return;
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
        listNeeded = true;
      if (request.kind === "bindCoordinator" && request.enable) {
        if (
          result.startText !== undefined &&
          result.tabId !== undefined &&
          props.insert
        )
          props.insert(result.tabId, result.startText);
      }
      if (request.kind === "startCoordinator") {
        startKey = "";
        startRequestId = "";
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
      if (current !== generation) return;
      setError(errorText(e));
      if (request.kind === "setTaskStatus") listNeeded = true;
      if (request.kind === "declineProposals") {
        const held = untrack(group);
        if (!held?.claimed && !held?.approvalId) {
          setGroup(undefined);
          listNeeded = true;
        }
      }
    } finally {
      pending = undefined;
      setBusy(false);
      void relist();
    }
  }
  function openContinue(row: string, member: Member) {
    if (pending || continuing()?.row === row) return;
    setContinuing({ row, member, text: "" });
  }
  function typeContinue(text: string) {
    const held = continuing();
    if (held) setContinuing({ ...held, text });
  }
  /** The person's Start approves this one worker: review, then approve. */
  async function startContinue() {
    const held = continuing();
    if (pending || !held?.text.trim()) return;
    pending = "approve";
    setConfirmStop(undefined);
    const current = ++generation;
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
        if (current !== generation) {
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
        if (current === generation) applyResult(started);
      } catch (e) {
        void withdraw(requestId, approvalId);
        setContinuing({ ...held, error: errorText(e) });
      } finally {
        // A partial launch may have escaped, so read the runs again.
        listNeeded = true;
        pending = undefined;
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
    if (startKey !== nextKey) {
      startKey = nextKey;
      startRequestId = newRequestId();
    }
    return act({
      kind: "startCoordinator",
      requestId: startRequestId,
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
    if (pending) return;
    pending = "replaceCoordinator";
    const current = ++generation;
    setBusy(true);
    setError("");
    try {
      const stopped = await send({ ...scope, kind: "stopCoordinator", tabId });
      if (current !== generation) return;
      applyResult(stopped);
      const requestId = newRequestId();
      startKey = "";
      startRequestId = "";
      const started = await send({
        ...scope,
        kind: "startCoordinator",
        requestId,
        provider,
        command,
        resume: false,
      });
      if (current !== generation) return;
      applyResult(started);
      if (started.tabId !== undefined) props.focus?.(started.tabId);
      listNeeded = true;
    } catch (e) {
      if (current === generation) setError(errorText(e));
    } finally {
      pending = undefined;
      setBusy(false);
      if (alive) void relist();
    }
  }
  async function changeApproval(mode: "ask" | "always") {
    if (pending) return;
    pending = "setApproval";
    const current = ++generation;
    setBusy(true);
    try {
      let result: WorkerResult | undefined;
      if (props.setApprovalMode) {
        await props.setApprovalMode(mode);
      } else {
        result = await send({ ...scope, kind: "setApproval", mode });
      }
      if (current !== generation) return;
      if (result?.runs) setRuns(result.runs);
      const next = mergeCatalog(catalog(), result ?? {});
      next.approval = result?.approval ?? mode;
      if (mode === "always") next.allowed = result?.allowed;
      setCatalog(next);
    } finally {
      pending = undefined;
      setBusy(false);
    }
  }
  function declineProposals(ids: string[]) {
    // Claimed workers are only held here; the host has nothing to decline.
    if (untrack(group)?.claimed) {
      if (pending) return;
      dropGroup();
      setError("");
      listNeeded = true;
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
  async function approveProposals(
    ids: string[],
    shown: Member[],
    allow: boolean,
  ) {
    if (pending) return;
    pending = "approveGroup";
    setConfirmStop(undefined);
    const current = ++generation;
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
          isCurrent: () => current === generation,
          onDraft: (members) => {
            state = { ...state, claimed: members };
            setGroup(state);
          },
          onAllow: (result) => {
            if (current === generation) applyResult(result);
          },
          onReserved: (result, reqId, appId) => {
            state = {
              ...state,
              requestId: reqId,
              approvalId: appId,
              failed: false,
              claimed: state.claimed ?? result.members?.map(withoutShown),
            };
            if (current === generation) {
              setGroup(state);
              if (result.runs) setRuns(result.runs);
            }
          },
          withdraw: (reqId, appId) => void withdraw(reqId, appId),
        });
        if (outcome.outcome === "approved") {
          forgetShown(ids);
          setGroup(undefined);
          if (current !== generation) return;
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
          listNeeded = true;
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
        if (current !== generation) return;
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
          listNeeded = true;
        } else {
          // Nothing was claimed here, so the group may be gone.
          forgetShown(ids);
          setGroup(undefined);
          listNeeded = true;
        }
      } finally {
        pending = undefined;
        setBusy(false);
        if (alive) void relist();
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
    if (pending) return;
    pending = "saveSettings";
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
      listNeeded = true;
    } catch (e) {
      setError(errorText(e));
    } finally {
      pending = undefined;
      setBusy(false);
      if (alive) void relist();
    }
  }

  return {
    props,
    scope,
    key,
    send,
    runs,
    setRuns,
    confirmStop,
    setConfirmStop,
    busy,
    config,
    catalog,
    error,
    group,
    shownFor,
    clearGroup,
    continuing,
    openContinue,
    typeContinue,
    closeContinue: () => setContinuing(undefined),
    startContinue,
    act,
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
    approveProposals,
    saveTeam,
    loadConfig,
    focus: (tabId: number) => {
      if (props.barInPanel) props.close?.(); // it would hide the tab
      props.focus?.(tabId);
    },
    onOpenFile:
      props.onOpenFile &&
      ((path: string) => {
        if (props.barInPanel) props.close?.(); // it would hide the file
        props.onOpenFile?.(path);
      }),
    onOpenWorktree: props.onOpenWorktree,
    worktreeRoot: () => props.worktreeRoot,
    activePane: () => props.activePane,
  };
}
