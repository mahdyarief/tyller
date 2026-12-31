import { Button } from "@/ui/button";
import { createSignal, onCleanup, Show } from "solid-js";
import { agentName } from "./AgentSelect";
import type { Allowed, FinishedTask, PasteState, Reach, Run, WorkerMessage } from "./WorkerPanel";

export type TaskRowData = {
  kind: "run" | "finished";
  checkout?: Run["checkout"];
  retryOf?: string;
  conversation?: Run["conversation"];
  id: string;
  title?: string;
  tabName: string;
  provider?: string;
  account?: string;
  model?: string;
  role?: string | null;
  state: string;
  pasteState?: PasteState;
  report?: string;
  artifact?: string;
  startedAt?: number;
  updatedAt?: number;
  endedAt?: number;
  tabId?: number;
  brief?: string;
  messages?: WorkerMessage[];
  revision?: number;
  canTakeover?: boolean;
  canReturn?: boolean;
  canStop?: boolean;
  canSend?: boolean;
  complete?: boolean;
  run?: Run;
  reach?: Reach;
  stoppedBy?: "coordinator";
  task?: number;
};

/** Names the row that holds the continue box; a list refresh keeps it. */
export const continueRow = (item: { id: string; task?: number }) =>
  item.task === undefined ? `run:${item.id}` : `task:${item.task}`;

export function runTask(run: Run): TaskRowData {
  return {
    ...run,
    kind: "run",
    id: run.runId,
    state: run.status,
    startedAt: run.startedAt ?? run.updatedAt,
    run,
  };
}

export function finishedTask(task: FinishedTask): TaskRowData {
  return {
    ...task,
    kind: "finished",
    id: task.taskId,
    tabName: task.tabName ?? task.title ?? task.taskId,
  };
}

export const TAKEN_OVER_NOTICE =
  "This agent was not started by Tyller. If its requests do not arrive, check its terminal.";

export const MISSING_NOTICE =
  "This agent has not connected to Tyller. Answer any question in its terminal, or stop it and start it again here.";

export const TOOLS_NOTICE =
  "Tyller also gives this agent its own tools for agents and tasks.";

export function reachNotice(
  reach: Reach | undefined,
  name: string,
  takenOver = false,
): string | undefined {
  if (reach === "missing")
    return takenOver ? TAKEN_OVER_NOTICE : MISSING_NOTICE;
  if (reach === "stopped_early")
    return `${name} stopped right after it started. Its terminal shows why; an update may help.`;
  return undefined;
}

export const PASTE_STATE_TEXT: Record<PasteState, string> = {
  typing: "Tyller is giving this agent its task. Do not type there yet.",
  not_ready:
    "The agent was not ready for text in time. Copy the task and paste it.",
  question:
    "The agent seems to ask something first. Answer it, then paste the task.",
  typed:
    "You typed in this terminal, so Tyller stopped. Paste the task when you are ready.",
  pasted:
    "The task may already be in the terminal. Check it there, then press Enter.",
};

export function pasteStateLine(
  state: PasteState | string | undefined,
): string | undefined {
  return typeof state === "string" && state in PASTE_STATE_TEXT
    ? PASTE_STATE_TEXT[state as PasteState]
    : undefined;
}

export function isTypingPaste(run: {
  status: string;
  pasteState?: string;
}): boolean {
  return run.status === "waiting_paste" && run.pasteState === "typing";
}

export function createMinuteClock(props?: { now?: number | (() => number) }) {
  if (props?.now !== undefined)
    return () => typeof props.now === "function" ? props.now() : (props.now ?? Date.now());
  const [now, setNow] = createSignal(Date.now());
  const timer = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(timer));
  return now;
}

export function formatTaskTime(
  timestamp: number | undefined,
  now: number,
  active: boolean,
) {
  if (timestamp === undefined) return "";
  const seconds = Math.max(0, Math.floor((now - timestamp) / 1000));
  if (seconds < 60) return "just now";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return active ? `${minutes} min` : `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return active ? `${hours} h` : `${hours} h ago`;
  const days = Math.floor(hours / 24);
  if (!active && days === 1) return "yesterday";
  return active ? `${days} d` : `${days} d ago`;
}

function providerNames(providers: string[]) {
  const names = providers.map(agentName);
  if (names.length <= 1) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

export function AllowedNotice(props: {
  allowed?: Allowed;
  canAllow?: boolean;
  onEnd: () => void;
  disabled?: boolean;
}) {
  return (
    <Show when={props.allowed}>
      {(allowed) => (
        <div class="flex min-w-0 flex-wrap items-center gap-2 text-xs">
          <span class="min-w-0 break-words text-koma-dim">
            Allowed for this session: {providerNames(allowed().providers ?? [])}
            , {allowed().atOnce} at once, {allowed().used} of {allowed().total}{" "}
            used.
          </span>
          <Show when={props.canAllow !== false}>
            <Button
              size="sm"
              variant="outline"
              disabled={props.disabled}
              onClick={props.onEnd}
            >
              End
            </Button>
          </Show>
        </div>
      )}
    </Show>
  );
}

export const DONE_STATES = new Set([
  "done",
  "failed",
  "stopped",
  "ended",
  "unknown",
  "complete",
]);

/** A start refused before a tab or process existed: failed, with no checkout
 * and no elapsed time. Such a record is an attempt, not a worker run. */
export function isNeverStartedRun(
  entry?: Pick<FinishedTask, "state" | "checkout" | "startedAt" | "endedAt">,
): boolean {
  return (
    !!entry &&
    entry.state === "failed" &&
    !entry.checkout &&
    entry.startedAt != null &&
    entry.startedAt === entry.endedAt
  );
}

/** The run that currently represents the task: the newest id that really
 * started. A pre-spawn failure never shadows the live worker in the badge,
 * actions or review. When every id is a refused attempt the newest still names
 * the failure. */
export function currentRunId(
  ids: readonly string[] | undefined,
  runs: readonly Run[],
  finished: readonly FinishedTask[],
): string | undefined {
  if (!ids?.length) return undefined;
  const live = new Set(runs.map((run) => run.runId));
  const phantom = (id: string) =>
    !live.has(id) &&
    isNeverStartedRun(finished.find((item) => item.taskId === id));
  for (let i = ids.length - 1; i >= 0; i--) {
    if (!phantom(ids[i])) return ids[i];
  }
  return ids[ids.length - 1];
}

/** Only the latest assignment can supply a live result. Older tabs may still
 * report progress, so only settled attempts belong in history. Refused starts
 * stay in history but never become the current attempt. A newest id with no
 * record leaves `current` empty and the newest available older attempt as the
 * collapsed `history[0]`, which the card labels “Last available”. */
export function taskAttempts(
  ids: readonly string[],
  runs: Run[],
  finished: FinishedTask[],
  expanded: boolean,
) {
  const currentId = currentRunId(ids, runs, finished);
  const resolve = (id: string, current: boolean): TaskRowData | undefined => {
    const run = runs.find((item) => item.runId === id);
    const entry = finished.find((item) => item.taskId === id);
    const attempt = run && (current || DONE_STATES.has(run.status))
      ? runTask(run)
      : entry && finishedTask(entry);
    return attempt || undefined;
  };
  let current: TaskRowData | undefined;
  const history: TaskRowData[] = [];
  for (let i = ids.length - 1; i >= 0; i--) {
    const id = ids[i];
    const isCurrent = id === currentId;
    const attempt = resolve(id, isCurrent);
    if (!attempt) continue;
    if (isCurrent) current = attempt;
    else history.push(attempt);
  }
  // A collapsed card shows the current attempt only; with none it keeps the
  // newest available fallback for the “Last available” line.
  if (!expanded) {
    return { current, history: current ? [] : history.slice(0, 1) };
  }
  return { current, history };
}

export function conversationLabel(value: Run["conversation"]) {
  if (value === "continues") return "Continued";
  if (value === "new") return "New conversation";
  return "";
}
