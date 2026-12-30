import type { WorkerEnd } from "@/features/terminal/EndedTerminal";
import { createSignal } from "solid-js";
import type { QuestionRow } from "./coordinator-chat/questionRows";
import type { RulesPlace } from "./rules";
import type { StopRequest } from "./StopRequests";

/** The stored team file. The panel changes only mcp and preserves other fields. */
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
  access?: "full" | "limited";
  approval?: "ask" | "always";
};

export type CheckoutSummary = {
  task: number;
  path: string;
  branch: string | null;
  base: string | null;
  integrationRef: string | null;
  dirty: boolean;
  approvedAutomatically?: boolean;
  lowDisk?: boolean;
  pin?: { id: string; runId: string; pinned: boolean };
  history?: { reason: string; removed: boolean; branchKept: boolean; tip: string; at: number }[];
  state: string;
};

export type Member = {
  placement?: "worktree" | "shared";
  placementError?: string;
  target?: string;
  checkout?: CheckoutSummary;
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
  retryOf?: string;
  model?: string;
  title?: string;
  tabName: string;
  brief: string;
  role?: string;
  skills?: string[];
  taskSkills?: string[];
  tools?: boolean;
  task?: number;
  /** What it does for a task with phases. */
  phase?: PhaseName;
};

export type Request =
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
  | { kind: "markReported"; runId: string; revision: number }
  | {
      kind: "sendMessage";
      questionRevision?: number;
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
  | { kind: "claimProposals"; ids: string[] }
  | { kind: "decideStop"; id: string; allow: boolean }
  | { kind: "list" }
  | { kind: "declineProposals"; ids: string[] }
  | { kind: "closedTasks"; before?: number }
  | { kind: "addTask"; requestId: string; title: string; note?: string }
  | { kind: "pinWorktree"; id: string; runId: string; pinned: boolean }
  | {
      kind: "setTaskStatus";
      task: number;
      revision: number;
      status: TaskStatus;
      stopWorker?: boolean;
    }
  | { kind: "snoozeTask"; task: number; revision: number; until: number | null }
  | {
      kind: "allowSession";
      ids: string[];
      commands: string[];
      atOnce: number;
      total: number;
    }
  | { kind: "endAllow" }
  | { kind: "setApproval"; mode: "ask" | "always" }
  | { kind: "setSubLevels"; levels: number }
  | { kind: "setPlanFirst"; on: boolean };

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
  checkout?: CheckoutSummary;
  canRetry?: boolean;
  retryOf?: string;
  conversation?: "new" | "continues";
  wait?: {
    reason: "input" | "trust" | "sign_in" | "timeout" | "clear" | "unknown";
    source: "report" | "prompt" | "readiness";
    observedAt: number;
  };
  runId: string;
  tabName: string;
  status: string;
  questionRevision?: number;
  recipient?: "person" | "coordinator";
  choices?: string[];
  suggestedIndex?: number;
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
  /** The name of the added account it runs with. */
  account?: string;
  complete?: boolean;
  /** Done, still open, and ready for its next task. */
  free?: boolean;
  canStop?: boolean;
  role?: string | null;
  canSend?: boolean;
  /** It has reported, so it reads no messages until its next task. */
  settled?: boolean;
  /** Only a person writes to it, in its own tab. */
  byHand?: boolean;
  /** The person gave it its prompt and may say that it is finished. */
  canReport?: boolean;
  startedAt?: number;
  updatedAt?: number;
  /** Last PTY output in Unix ms, only while the host confirms silence. */
  quietSince?: number;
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

export type PhaseName = "plan" | "execute" | "review" | "test";

/** What a task goes through. The host moves it by what happened. */
export type TaskPhase = { name: PhaseName; done: boolean; now: boolean };

export type TaskPlan = {
  goal: string;
  parts: { work: string; worker: string; files: string }[];
  verify: string;
  /** False while the owner still has to approve it. */
  approved?: boolean;
};

type TestOutcome = "passed" | "failed" | "untested" | "not_applicable";

export type TaskSummary = {
  testOutcome?: TestOutcome;
  done: string;
  /** How, one per part of the plan. */
  parts: string[];
  files: string[];
  passed: number;
  total: number;
  unchecked: string;
  /** The worker that ran the tests, else the Coordinator did. */
  testedBy?: string;
};

export type TaskItem = {
  /** None on questions and on tasks from before phases. */
  phases?: TaskPhase[];
  testPolicy?: "must_pass" | "investigation" | "not_applicable";
  testOutcome?: TestOutcome;
  testCounts?: { passed: number; total: number };
  combined?: boolean;
  reviewResult?: "passed" | "failed" | "unchecked";
  plan?: TaskPlan | null;
  summary?: TaskSummary | null;
  checked?: boolean;
  decision?: {
    questions?: QuestionRow[];
    revision: number;
    planApproval?: boolean;
    question: string;
    choices: string[];
    recommended?: string | null;
    confirm: boolean;
    closed?: boolean;
    /** The finished task this follows: the last choice stops, the others start work. */
    next?: number | null;
    answer?: string | null;
  };
  checkout?: CheckoutSummary;
  /** The idle worker the host would continue this task with. */
  reuse?: { runId: string; name: string; provider: string; model?: string | null; role?: string | null; placement?: "shared" | null };
  id: number;
  title: string;
  status: TaskStatus;
  stored?: TaskStatus;
  note?: string;
  doneMeans?: string;
  setBy?: string;
  revision: number;
  runs?: string[];
  /** The task this one is a part of. */
  parentTask?: number;
  /** Its worker split this part off, not the Coordinator. */
  byWorker?: boolean;
  /** The worker that split this part off and checks it. */
  reportsTo?: string;
  /** Commits and pull requests, the newest last. */
  links?: string[];
  branch?: string;
  reason?: TaskReason;
  createdAt?: number;
  updatedAt?: number;
  /** Only while it is snoozed and nothing open asks. */
  snoozedUntil?: number;
  /** It waits for the turn limit until about then, in Unix seconds, and goes on by itself. */
  turnAt?: number;
  /** The number of the newest entry of its history. */
  activity?: number;
};

export type WorkerMessage = {
  sender: string;
  text: string;
  artifact?: string;
};

export type FinishedTask = {
  checkout?: CheckoutSummary;
  retryOf?: string;
  taskId: string;
  title?: string;
  tabName?: string;
  provider?: string;
  model?: string;
  /** The name of the added account it runs with. */
  account?: string;
  role?: string;
  state: string;
  report?: string;
  artifact?: string;
  startedAt?: number;
  endedAt?: number;
  /** Only for a worker lost in a restart whose tab is still open. */
  tabId?: number;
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
  /** The name of the added account it runs with. */
  account?: string;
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
  /** `why` says why the host asks. */
  proposals?: { id: string; member: Member; why?: string | null }[];
  members?: Member[];
  path?: string;
  opened?: boolean;
  finished?: FinishedTask[];
  ended?: WorkerEnd[];
  tasks?: TaskItem[];
  /** There are closed tasks older than those in `tasks`. */
  closedMore?: boolean;
  /** Answer to `closedTasks`: older closed tasks, and the number to go on before. */
  closed?: TaskItem[];
  closedNext?: number;
  canSetStatus?: boolean;
  canClear?: boolean;
  /** When the first automatic cleanup removes old finished tasks. */
  cleanupAt?: number | null;
  /** Grows when finished tasks were removed. */
  cleaned?: number;
  canStart?: boolean;
  lastProvider?: string;
  /** Per agent id, the options Tyller adds to its command. */
  added?: Record<string, string>;
  /** The agent ids that will ask whether to trust this Space: it holds the home folder. */
  trustAsked?: string[];
  coordinatorState?: CoordinatorState;
  access?: "full" | "limited";
  approval?: "ask" | "always";
  canSetApproval?: boolean;
  /** Levels of workers below the Coordinator's own ones; 0 is off. */
  subWorkerLevels?: number;
  /** The owner approves the plan of a feature before its workers start. */
  planFirst?: boolean;
  allowed?: Allowed;
  canAllow?: boolean;
  tabId?: number;
  startText?: string;
};

export function createWorkerSnapshot() {
  return { catalog: createSignal<WorkerResult>(), runs: createSignal<Run[]>([]) };
}

export type WorkerSessionProps = {
  snapshot?: ReturnType<typeof createWorkerSnapshot>;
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
  setApprovalMode?: (mode: "ask" | "always") => void | Promise<void>;
  /** A task to show opened, by its run; a new object asks again. */
  openRun?: { runId: string } | { taskId: number; key: string };
  openChatTask?: (taskId: number) => void;
  /** The approval bar is at the foot of this panel, not below the terminal. */
  barInPanel?: boolean;
};

export type WorkerPanelProps = WorkerSessionProps & {
  chat?: boolean;
  focused?: number;
  openChat?: () => void;
  /** The board of all Spaces, starting with this one. */
  openBoard?: () => void;
  toggleTasks?: () => void;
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
export const continues = new Map<string, Continuing>();

/** Starts that still run after their panel has closed. */
export const flights = new Map<string, Promise<void>>();

/** Shared review state; the bar and the panel see the same held group. */
export const groupStore = new Map<string, GroupReview>();

export const [groupVersion, setGroupVersion] = createSignal(0);

/** The Spaces whose approval bar the app shows now. */
export const [bars, setBars] = createSignal<string[]>([]);

/** What each group was first shown as, so a later list cannot change it silently. */
export const seenGroups = new Map<string, Member[]>();

export const staleSeen = new Set<string>();

function defined(result: WorkerResult): Partial<WorkerResult> {
  const kept: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(result)) {
    if (value !== undefined) kept[name] = value;
  }
  return kept as Partial<WorkerResult>;
}

export function mergeCatalog(
  previous: WorkerResult | undefined,
  result: WorkerResult,
) {
  return { ...(previous ?? {}), ...defined(result) } as WorkerResult;
}
