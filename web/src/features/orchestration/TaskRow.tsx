import { writeClipboardText } from "@/core/textClipboard";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { MoreHorizontalIcon } from "@hugeicons/core-free-icons";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { agentName } from "./AgentSelect";
import ContinueBox from "./ContinueBox";
import { PasteText, pasteHint } from "./PasteText";
import StatusMenu, { MenuOpenWatcher, StatusText } from "./TaskStatus";
import WorkerHandoff, { MessageForm, OpenFileButton } from "./WorkerHandoff";
import type {
  Allowed,
  CoordinatorState,
  FinishedTask,
  PasteState,
  Reach,
  Run,
  TaskItem,
  TaskStatus,
  WorkerMessage,
  WorkerSession,
} from "./WorkerPanel";

export type TaskRowData = {
  kind: "run" | "finished";
  id: string;
  title?: string;
  tabName: string;
  provider?: string;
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
    kind: "run",
    id: run.runId,
    title: run.title,
    tabName: run.tabName,
    provider: run.provider,
    model: run.model,
    role: run.role,
    state: run.status,
    pasteState: run.pasteState,
    report: run.report,
    artifact: run.artifact,
    startedAt: run.startedAt ?? run.updatedAt,
    updatedAt: run.updatedAt,
    tabId: run.tabId,
    brief: run.brief,
    messages: run.messages,
    revision: run.revision,
    canTakeover: run.canTakeover,
    canReturn: run.canReturn,
    canStop: run.canStop,
    canSend: run.canSend,
    complete: run.complete,
    reach: run.reach,
    run,
  };
}

export function finishedTask(task: FinishedTask): TaskRowData {
  const name = task.tabName ?? task.title ?? task.taskId;
  return {
    kind: "finished",
    id: task.taskId,
    title: task.title,
    tabName: name,
    provider: task.provider,
    model: task.model,
    role: task.role,
    state: task.state,
    report: task.report,
    artifact: task.artifact,
    startedAt: task.startedAt,
    endedAt: task.endedAt,
    reach: task.reach,
    stoppedBy: task.stoppedBy,
  };
}

export const TAKEN_OVER_NOTICE =
  "This agent was not started by Tyller. If its requests do not arrive, start a new coordinator here.";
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

export function coordinatorReachNotice(
  state: CoordinatorState | undefined,
): string | undefined {
  if (!state) return undefined;
  const name = state.provider
    ? agentName(state.provider)
    : (state.name ?? "coordinator");
  return reachNotice(state.reach, name, state.byHand === true);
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

export function createMinuteClock() {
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

const DONE_STATES = new Set([
  "done",
  "failed",
  "stopped",
  "ended",
  "unknown",
  "complete",
]);

export default function TaskRow(props: {
  item: TaskRowData;
  session: WorkerSession;
  now?: number | (() => number);
  onContinue?: (item: TaskRowData) => void;
}) {
  const session = props.session;
  const [open, setOpen] = createSignal(false);
  const [ownNow, setOwnNow] = createSignal(Date.now());
  if (props.now === undefined) {
    const timer = setInterval(() => setOwnNow(Date.now()), 60_000);
    onCleanup(() => clearInterval(timer));
  }
  const now = () =>
    typeof props.now === "function" ? props.now() : (props.now ?? ownNow());
  const item = () => props.item;
  const title = () => item().title?.trim() || item().tabName || item().id;
  const active = () => item().kind === "run" && !DONE_STATES.has(item().state);
  const time = () =>
    formatTaskTime(
      item().kind === "finished"
        ? (item().endedAt ?? item().startedAt)
        : (item().startedAt ?? item().updatedAt),
      now(),
      active(),
    );
  const meta = () => {
    const parts: string[] = [];
    const titleText = item().title?.trim();
    if (titleText) parts.push(item().tabName);
    const provider = item().provider;
    const model = item().model;
    const role = item().role;
    if (provider) parts.push(agentName(provider));
    if (model) parts.push(model);
    if (role) parts.push(role);
    const at = time();
    if (at) parts.push(at);
    return parts.join(" · ");
  };
  const disabled = () => session.busy();
  const stop = () => {
    const run = item().run;
    if (!run) return;
    session.setConfirmStop({
      runId: run.runId,
      tabName: run.tabName,
      provider: run.provider,
      revision: run.revision,
    });
  };
  const move = (kind: "takeover" | "returnRun") => {
    const run = item().run;
    if (!run) return;
    void session.act({
      kind,
      runId: run.runId,
      revision: run.revision,
    });
  };
  const [writing, setWriting] = createSignal(false);
  const [notCopied, setNotCopied] = createSignal(false);
  const asks = () => item().state === "question";
  const writes = () => {
    const run = item().run;
    return run?.canSend && !run.byHand ? run : undefined;
  };
  const pasteLine = () => pasteStateLine(item().pasteState);
  const reachText = () => {
    const provider = item().provider;
    return reachNotice(
      item().reach,
      provider ? agentName(provider) : item().tabName,
    );
  };
  const typingPaste = () =>
    isTypingPaste({ status: item().state, pasteState: item().pasteState });
  return (
    <article class="flex min-w-0 flex-col gap-1 border-b border-koma-border pb-2">
      <div class="flex min-w-0 items-start gap-2">
        <button
          type="button"
          class="flex min-w-0 flex-1 flex-col items-start gap-1 text-left"
          aria-expanded={open() ? "true" : "false"}
          onClick={() => setOpen(!open())}
        >
          <strong class="w-full truncate" title={title()}>
            {title()}
          </strong>
          <span class="w-full truncate text-koma-dim" title={meta()}>
            {meta()}
          </span>
        </button>
        <div class="flex shrink-0 flex-wrap items-center gap-1">
          <Show when={item().canTakeover}>
            <Button
              size="sm"
              variant="outline"
              disabled={disabled()}
              onClick={() => move("takeover")}
            >
              Take over
            </Button>
          </Show>
          <Show when={item().canReturn}>
            <Button
              size="sm"
              variant="outline"
              disabled={disabled()}
              aria-label={`Return to coordinator: ${item().tabName}`}
              onClick={() => move("returnRun")}
            >
              Return to coordinator
            </Button>
          </Show>
          <Show when={item().canStop}>
            <Button
              size="sm"
              variant="outline"
              disabled={disabled()}
              aria-label={`Stop ${item().tabName}`}
              onClick={stop}
            >
              Stop
            </Button>
          </Show>
        </div>
      </div>
      <Show when={item().state === "question"}>
        <p class="whitespace-pre-wrap break-words text-amber-600 dark:text-amber-400">
          Question: {item().report ?? "Needs your answer"}
        </p>
      </Show>
      <Show when={(asks() || writing()) && writes()}>
        {(run) => (
          <MessageForm
            scope={session.scope}
            run={run()}
            disabled={disabled()}
            send={session.send}
            onSnapshot={session.setRuns}
            onClose={writing() ? () => setWriting(false) : undefined}
          />
        )}
      </Show>
      <Show when={item().state === "failed"}>
        <p class="flex min-w-0 flex-wrap items-baseline gap-1">
          <span class="text-destructive">Failed.</span>
          <span class="min-w-0 break-words text-koma-dim">
            {item().report ?? ""}
          </span>
        </p>
      </Show>
      <Show when={item().kind === "finished" && item().state === "done"}>
        <p class="flex min-w-0 flex-wrap items-baseline gap-1">
          <span class="text-koma-accent">Done.</span>
          <span class="min-w-0 break-words text-koma-dim">
            {item().report ?? ""}
          </span>
        </p>
      </Show>
      <Show when={item().kind === "finished" && item().state === "stopped"}>
        <p class="flex min-w-0 flex-wrap items-baseline gap-1">
          <span class="text-koma-dim">
            {item().stoppedBy ? "Stopped by the coordinator." : "Stopped."}
          </span>
          <span class="min-w-0 break-words text-koma-dim">
            {item().report ?? ""}
          </span>
        </p>
      </Show>
      <Show
        when={
          item().kind === "finished" &&
          (item().state === "ended" || item().state === "unknown")
        }
      >
        <p class="break-words text-koma-dim">
          Ended with Tyller, result unknown
        </p>
      </Show>
      <Show
        when={
          item().kind === "run" &&
          item().state !== "question" &&
          item().state !== "failed" &&
          item().report
        }
      >
        <p class="break-words text-koma-dim">{item().report}</p>
      </Show>
      <Show
        when={item().state === "waiting_paste" && (pasteLine() || item().brief)}
      >
        <div class="flex min-w-0 flex-col items-start gap-1">
          <Show
            when={pasteLine()}
            fallback={
              <p class="break-words text-koma-dim">
                {pasteHint(item().tabName)}
              </p>
            }
          >
            {(line) => (
              <p
                role="status"
                aria-live="polite"
                class="break-words text-koma-dim"
              >
                {line()}
              </p>
            )}
          </Show>
          <Show when={item().brief}>
            {(brief) => (
              <PasteText
                text={brief()}
                tabId={item().tabId}
                focus={session.focus}
                typing={typingPaste()}
              />
            )}
          </Show>
        </div>
      </Show>
      <Show when={item().run && session.confirmStop()?.runId === item().id}>
        {(_same) => {
          const pending = () => session.confirmStop();
          return (
            <Show when={pending()}>
              {(stopInfo) => (
                <div
                  role="group"
                  aria-label={`Confirm stop ${stopInfo().tabName}`}
                  class="flex flex-col gap-1 border-l-2 border-destructive pl-2 text-xs"
                >
                  <p class="break-words">
                    Stop {stopInfo().tabName} ·{" "}
                    {stopInfo().provider
                      ? agentName(stopInfo().provider ?? "")
                      : "unknown agent"}
                    ? Stops the worker process and may lose unsaved work.
                  </p>
                  <div class="flex flex-wrap gap-2">
                    <Button
                      size="sm"
                      variant="destructive"
                      disabled={disabled()}
                      onClick={() => session.confirmStopRun()}
                    >
                      Confirm stop
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={disabled()}
                      onClick={() => session.setConfirmStop(undefined)}
                    >
                      Cancel
                    </Button>
                  </div>
                </div>
              )}
            </Show>
          );
        }}
      </Show>
      <div class="flex min-w-0 flex-wrap items-center gap-2">
        <Show
          when={
            item().kind === "run" &&
            item().tabId !== undefined &&
            !(
              item().state === "waiting_paste" &&
              item().brief &&
              !typingPaste()
            )
          }
        >
          <Button
            size="sm"
            variant="outline"
            onClick={() => {
              const tabId = item().tabId;
              if (tabId !== undefined) session.focus(tabId);
            }}
          >
            Open tab
          </Button>
        </Show>
        <Show when={open() && !asks() && !writing() && writes()}>
          <Button size="sm" variant="outline" onClick={() => setWriting(true)}>
            Message
          </Button>
        </Show>
        <Show when={open() && handedBrief(item().run)}>
          {(run) => (
            <Button
              size="sm"
              variant="outline"
              onClick={() => copyBrief(run(), session.focus, setNotCopied)}
            >
              Copy & open tab
            </Button>
          )}
        </Show>
        <Show when={item().kind === "finished"}>
          <Button
            size="sm"
            variant="outline"
            aria-expanded={open() ? "true" : "false"}
            onClick={() => setOpen(!open())}
          >
            View result
          </Button>
        </Show>
        <Show
          when={
            (item().kind === "finished" ||
              (item().kind === "run" && item().state === "complete")) &&
            props.onContinue
          }
        >
          <Button
            size="sm"
            variant="outline"
            data-continue=""
            disabled={disabled()}
            onClick={() => props.onContinue?.(item())}
          >
            Continue
          </Button>
        </Show>
      </div>
      <Show when={notCopied() && handedBrief(item().run)}>
        {(run) => (
          <PasteText
            text={run().brief!}
            tabId={run().tabId}
            focus={session.focus}
            failed
          />
        )}
      </Show>
      <Show when={session.continuing()?.row === continueRow(item())}>
        <ContinueBox session={session} canStart={!!props.onContinue} />
      </Show>
      <Show when={open()}>
        <div class="flex min-w-0 flex-col gap-2 border-l-2 border-koma-border pl-2">
          <Show when={item().kind === "finished" && item().artifact}>
            {(path) => (
              <div class="flex min-w-0 flex-wrap items-center gap-2">
                <code class="min-w-0 break-all text-koma-dim">{path()}</code>
                <Show when={session.onOpenFile}>
                  <OpenFileButton
                    scope={session.scope}
                    runId={item().id}
                    revision={0}
                    path={path()}
                    ariaLabel={`Open artifact ${path()}`}
                    disabled={disabled()}
                    send={session.send}
                    onOpen={session.onOpenFile}
                  />
                </Show>
              </div>
            )}
          </Show>
          <Show when={item().run}>
            {(run) => (
              <WorkerHandoff
                scope={session.scope}
                run={run()}
                disabled={disabled()}
                send={session.send}
                onOpen={session.onOpenFile}
              />
            )}
          </Show>
        </div>
      </Show>
      <Show when={reachText()}>
        {(line) => (
          <p
            role="status"
            aria-live="polite"
            class="min-w-0 break-words text-koma-dim"
          >
            {line()}
          </p>
        )}
      </Show>
    </article>
  );
}

export type TaskItemRowProps = {
  task: TaskItem;
  session: WorkerSession;
  now?: number | (() => number);
  opened?: boolean;
  onToggleOpened?: () => void;
  onOpen?: () => void;
  onMenuOpen?: (id: number, open: boolean) => void;
  onConfirmOpen?: (open: boolean) => void;
  onContinue?: (item: TaskRowData) => void;
  proposals?: readonly {
    id: string;
    member: { tabName: string; task?: number };
  }[];
};

export function taskNewestRun(task: TaskItem, runs: Run[]): Run | undefined {
  for (let i = (task.runs ?? []).length - 1; i >= 0; i--) {
    const run = runs.find((item) => item.runId === task.runs![i]);
    if (run) return run;
  }
  return undefined;
}

/** A task the person has pasted and nobody has reported on: when the paste
 * went wrong it can be copied once more. */
function handedBrief(run: Run | undefined): Run | undefined {
  return run?.status === "running" && run.brief && run.tabId !== undefined
    ? run
    : undefined;
}

/** Called inside the click: browsers refuse a later copy. */
function copyBrief(
  run: Run,
  focus: (tabId: number) => void,
  onFailed: (failed: boolean) => void,
) {
  void writeClipboardText(run.brief!).then(
    () => {
      onFailed(false);
      focus(run.tabId!);
    },
    () => onFailed(true),
  );
}

export function taskLiveRun(task: TaskItem, runs: Run[]): Run | undefined {
  const list: Run[] = [];
  for (const id of task.runs ?? []) {
    const run = runs.find((item) => item.runId === id);
    if (run) list.push(run);
  }
  for (let i = list.length - 1; i >= 0; i--)
    if (!DONE_STATES.has(list[i].status)) return list[i];
  return undefined;
}

export function TaskItemRow(props: TaskItemRowProps) {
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
  const newest = () => runsForTask().at(-1);
  const lastFinished = () => {
    if (runsForTask().length) return undefined;
    const finished = session.catalog()?.finished;
    if (!finished?.length) return undefined;
    const ids = task().runs ?? [];
    for (let i = ids.length - 1; i >= 0; i--) {
      const entry = finished.find((item) => item.taskId === ids[i]);
      if (entry) return finishedTask(entry);
    }
    return undefined;
  };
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
        const bar = props.session.props.barInPanel
          ? "in the bar below."
          : "in the bar below the terminal.";
        return `Approve the worker ${name ? `${name} ` : ""}${bar}`;
      }
      if (reason === "stop") return task().note || "Stop requested";
      if (reason === "brief") {
        const run = newest();
        return (
          (run ? pasteStateLine(run.pasteState) : undefined) ??
          pasteHint(run?.tabName)
        );
      }
      return task().note || "Needs you";
    }
    const note = task().note ?? "";
    const stopped = "Stopped by the coordinator";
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
    return run?.status === "question" && !closed ? run : undefined;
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
    return !!run && run.status === "waiting_paste" && !isTypingPaste(run);
  };
  // Freebuff's card has one button; the others are in its menu.
  const onlyCopy = () => waitingBrief() && !!newest()?.byHand;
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
  const canContinue = () => !!props.onContinue && !liveRun();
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

  return (
    <article
      ref={(el) => {
        rowRef = el;
      }}
      data-task-id={task().id}
      class="flex min-w-0 flex-col gap-1"
    >
      <div class="agents-task-head min-w-0">
        <div class="self-center">
          <Show
            when={session.catalog()?.canSetStatus === true}
            fallback={
              <span class="flex min-h-11 min-w-11 shrink-0 items-center justify-center px-1">
                <StatusText status={task().status} />
              </span>
            }
          >
            <StatusMenu
              task={task()}
              disabled={session.busy()}
              cancelBlocked={cancelBlocked()}
              onPick={pickStatus}
              onOpenChange={setStatusMenuOpen}
            />
          </Show>
        </div>
        <button
          type="button"
          class="flex min-w-0 flex-col items-start justify-center gap-0 py-1 text-left leading-[18px]"
          aria-expanded={props.opened ? "true" : "false"}
          onClick={() => props.onToggleOpened?.()}
        >
          <strong data-task-title class="w-full truncate" title={title()}>
            {title()}
          </strong>
          <span
            data-task-meta
            class="w-full truncate text-koma-dim"
            title={meta()}
          >
            {meta()}
          </span>
        </button>
        <div class="self-center">
          <Show when={hasActions()}>
            <DropdownMenu
              label={`More: ${title()}`}
              align="end"
              trigger={({ id, triggerId, open, toggle, onKeyDown }) => (
                <>
                  <MenuOpenWatcher open={open} onChange={setMoreMenuOpen} />
                  <Button
                    id={triggerId}
                    variant="ghost"
                    size="icon-sm"
                    aria-haspopup="menu"
                    aria-expanded={open() ? "true" : "false"}
                    aria-controls={open() ? id : undefined}
                    aria-label={`More: ${title()}`}
                    data-continue=""
                    disabled={session.busy()}
                    onClick={toggle}
                    onKeyDown={onKeyDown}
                  >
                    <Icon
                      icon={MoreHorizontalIcon}
                      size={16}
                      strokeWidth={1.5}
                    />
                  </Button>
                </>
              )}
            >
              {() => (
                <>
                  <Show when={openTabId() !== undefined}>
                    <MenuItem
                      class="min-h-7 py-0 text-xs"
                      onSelect={() => {
                        const tabId = openTabId();
                        if (tabId !== undefined) session.focus(tabId);
                      }}
                    >
                      Open tab
                    </MenuItem>
                  </Show>
                  <Show when={handedBrief(newest())}>
                    {(run) => (
                      <MenuItem
                        class="min-h-7 py-0 text-xs"
                        onSelect={() =>
                          copyBrief(run(), session.focus, setNotCopied)
                        }
                      >
                        Copy & open tab
                      </MenuItem>
                    )}
                  </Show>
                  <Show when={!writesNow() && writes()}>
                    {(run) => (
                      <MenuItem
                        class="min-h-7 py-0 text-xs"
                        onSelect={() => setWriting(run().runId)}
                      >
                        Message
                      </MenuItem>
                    )}
                  </Show>
                  <Show when={stopRun()}>
                    {(run) => (
                      <MenuItem
                        class="min-h-7 py-0 text-xs"
                        onSelect={() => stopWorker(run())}
                      >
                        Stop worker
                      </MenuItem>
                    )}
                  </Show>
                  <Show when={newest()?.canTakeover}>
                    <MenuItem
                      class="min-h-7 py-0 text-xs"
                      onSelect={() => {
                        const run = newest();
                        if (run) move("takeover", run);
                      }}
                    >
                      Take over
                    </MenuItem>
                  </Show>
                  <Show when={newest()?.canReturn}>
                    <MenuItem
                      class="min-h-7 py-0 text-xs"
                      onSelect={() => {
                        const run = newest();
                        if (run) move("returnRun", run);
                      }}
                    >
                      Return to coordinator
                    </MenuItem>
                  </Show>
                  <Show when={canContinue()}>
                    <MenuItem
                      class="min-h-7 py-0 text-xs"
                      onSelect={() => props.onContinue?.(rowData())}
                    >
                      Continue with a new worker
                    </MenuItem>
                  </Show>
                </>
              )}
            </DropdownMenu>
          </Show>
        </div>
        <Show when={noteText()}>
          {(text) => (
            <p
              data-task-note
              class={`col-start-2 col-end-4 min-w-0 whitespace-pre-wrap break-words ${
                task().status === "needs_you"
                  ? "text-amber-600 dark:text-amber-400"
                  : "text-koma-dim"
              }`}
            >
              {text()}
            </p>
          )}
        </Show>
      </div>
      <Show when={writesNow()}>
        {(run) => (
          <div class="ml-9 min-w-0">
            <MessageForm
              scope={session.scope}
              run={run()}
              disabled={session.busy()}
              send={session.send}
              onSnapshot={session.setRuns}
              onClose={writing() ? () => setWriting(undefined) : undefined}
            />
          </div>
        )}
      </Show>
      <Show
        when={
          !props.opened && asking()?.byHand && asking()?.tabId !== undefined
        }
      >
        <div class="ml-9">
          <Button
            size="sm"
            variant="outline"
            onClick={() => session.focus(asking()!.tabId!)}
          >
            Open tab
          </Button>
        </div>
      </Show>
      <Show when={notCopied() && handedBrief(newest())}>
        {(run) => (
          <div class="ml-9 flex min-w-0 flex-col items-start gap-1">
            <PasteText
              text={run().brief!}
              tabId={run().tabId}
              focus={session.focus}
              failed
            />
          </div>
        )}
      </Show>
      <Show when={session.continuing()?.row === `task:${task().id}`}>
        <div class="ml-9 min-w-0">
          <ContinueBox session={session} canStart={canContinue()} />
        </div>
      </Show>
      <Show when={ask()}>
        {(pending) => (
          <div
            role="group"
            aria-label="Confirm cancel task"
            class="ml-9 flex flex-col gap-2 border-l-2 border-destructive pl-2 text-xs"
          >
            <p class="break-words">
              {pending().kind === "stop"
                ? `Cancel this task and stop ${pending().run.tabName}? Unsaved work may be lost.`
                : `Cancel this task? ${pending().run.tabName} is your worker now, so its terminal stays open.`}
            </p>
            <div class="flex flex-wrap gap-2">
              <Button variant="destructive" onClick={confirmCancel}>
                {pending().kind === "stop" ? "Cancel and stop" : "Cancel task"}
              </Button>
              <Button
                variant="outline"
                data-back=""
                onClick={() => setAsk(undefined)}
              >
                Back
              </Button>
            </div>
          </div>
        )}
      </Show>
      <Show when={stopTarget()}>
        {(stop) => (
          <div
            role="group"
            aria-label={`Confirm stop ${stop().tabName}`}
            class="ml-9 flex flex-col gap-1 border-l-2 border-destructive pl-2 text-xs"
          >
            <p class="break-words">
              Stop {stop().tabName} ·{" "}
              {stop().provider
                ? agentName(stop().provider ?? "")
                : "unknown agent"}
              ? Stops the worker process and may lose unsaved work.
            </p>
            <div class="flex flex-wrap gap-2">
              <Button
                variant="destructive"
                disabled={session.busy()}
                onClick={() => session.confirmStopRun()}
              >
                Confirm stop
              </Button>
              <Button
                variant="outline"
                disabled={session.busy()}
                onClick={() => session.setConfirmStop(undefined)}
              >
                Cancel
              </Button>
            </div>
          </div>
        )}
      </Show>
      <Show when={props.opened}>
        <div class="ml-9 flex min-w-0 flex-col gap-2 border-l-2 border-koma-border pl-2">
          <Show when={resultOpen()}>
            <Show when={!asking() && reportText()}>
              {(report) => (
                <p class="whitespace-pre-wrap break-words">{report()}</p>
              )}
            </Show>
          </Show>
          <Show when={newest()}>
            {(run) => (
              <Show when={run().status === "waiting_paste" && run().brief}>
                <div class="flex min-w-0 flex-col items-start gap-1">
                  <Show when={pasteStateLine(run().pasteState)}>
                    {(line) => (
                      <p
                        role="status"
                        aria-live="polite"
                        class="break-words text-koma-dim"
                      >
                        {line()}
                      </p>
                    )}
                  </Show>
                  <PasteText
                    text={run().brief!}
                    tabId={run().tabId}
                    focus={session.focus}
                    typing={isTypingPaste(run())}
                  />
                </div>
              </Show>
            )}
          </Show>
          <Show when={artifactPath()}>
            {(path) => (
              <div class="flex min-w-0 flex-wrap items-center gap-2">
                <code class="min-w-0 break-all text-koma-dim">{path()}</code>
                <Show when={session.onOpenFile}>
                  <OpenFileButton
                    scope={session.scope}
                    runId={newest()?.runId ?? lastFinished()?.id ?? ""}
                    revision={newest()?.revision ?? 0}
                    path={path()}
                    disabled={session.busy()}
                    send={session.send}
                    onOpen={session.onOpenFile}
                  />
                </Show>
              </div>
            )}
          </Show>
          <div class="flex min-w-0 flex-wrap items-center gap-2">
            <Show
              when={
                newest()?.tabId !== undefined &&
                !(waitingBrief() && newest()?.brief)
              }
            >
              <Button
                variant="outline"
                onClick={() => {
                  const tabId = newest()?.tabId;
                  if (tabId !== undefined) session.focus(tabId);
                }}
              >
                Open tab
              </Button>
            </Show>
            <Show when={!onlyCopy() && stopRun()}>
              {(run) => (
                <Button
                  variant="outline"
                  disabled={session.busy()}
                  onClick={() => stopWorker(run())}
                >
                  Stop worker
                </Button>
              )}
            </Show>
            <Show when={!onlyCopy() && newest()?.canTakeover}>
              <Button
                variant="outline"
                disabled={session.busy()}
                onClick={() => {
                  const run = newest();
                  if (run) move("takeover", run);
                }}
              >
                Take over
              </Button>
            </Show>
            <Show when={newest()?.canReturn}>
              <Button
                variant="outline"
                disabled={session.busy()}
                onClick={() => {
                  const run = newest();
                  if (run) move("returnRun", run);
                }}
              >
                Return to coordinator
              </Button>
            </Show>
            <Show when={showViewResult()}>
              <Button
                variant="outline"
                onClick={() => setResultOpen((value) => !value)}
              >
                View result
              </Button>
            </Show>
          </div>
          <Show when={newest()}>
            {(run) => (
              <WorkerHandoff
                scope={session.scope}
                run={{ ...run(), artifact: undefined }}
                disabled={session.busy()}
                send={session.send}
                onOpen={session.onOpenFile}
              />
            )}
          </Show>
        </div>
      </Show>
      <Show when={reach()}>
        {(line) => (
          <p
            role="status"
            aria-live="polite"
            class="min-w-0 break-words pl-9 text-koma-dim"
          >
            {line()}
          </p>
        )}
      </Show>
    </article>
  );
}
