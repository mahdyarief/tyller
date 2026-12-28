import { TaskPill, workerLabel } from "./TaskPill";
import { quietWorker } from "./workerStatus";
import Checkout from "./Checkout";
import StartWait, { startReason } from "./StartWait";
import { Button } from "@/ui/button";
import { createSignal, onCleanup, Show } from "solid-js";
import { agentName } from "./AgentSelect";
import ContinueBox from "./ContinueBox";
import { PasteText, pasteHint } from "./PasteText";
import WorkerHandoff, { MessageForm, OpenFileButton } from "./WorkerHandoff";
import type { WorkerSession } from "./WorkerPanel";
import { DONE_STATES, formatTaskTime, pasteStateLine, reachNotice, isTypingPaste, continueRow } from "./TaskRowModel";
import type { TaskRowData } from "./TaskRowModel";
import { handedBrief, copyBrief } from "./TaskItemRow";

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
    <article class="flex min-w-0 flex-col gap-1 rounded-lg bg-koma-hover p-2">
      <div class="flex min-w-0 flex-wrap items-start gap-2">
        <button
          type="button"
          class="flex min-w-0 flex-1 flex-col items-start gap-1 text-left"
          aria-expanded={open() ? "true" : "false"}
          onClick={() => setOpen(!open())}
        >
          <strong class="w-full text-[13px] [overflow-wrap:anywhere]" title={title()}>
            {title()}
          </strong>
          <TaskPill label={item().state === "running" && quietWorker(item().run, now()) ? "Needs check" : workerLabel(item().state)} />
          <span class="w-full truncate text-koma-dim" title={meta()}>
            {meta()}
          </span>
        </button>
        <div class="flex min-w-0 flex-wrap items-center gap-1">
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
      <Show when={open() || item().checkout?.dirty || item().checkout?.lowDisk || item().checkout?.history?.length}>
        <Checkout value={item().checkout} />
      </Show>
      <StartWait run={item().run} focus={session.focus} showButton={!!item().brief} />
      <Show
        when={item().state === "waiting_paste" && (pasteLine() || item().brief)}
      >
        <div class="flex min-w-0 flex-col items-start gap-1">
          <Show
            when={!startReason(item().run) && pasteLine()}
            fallback={!startReason(item().run) &&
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

export type { TaskRowData } from "./TaskRowModel";

export { continueRow } from "./TaskRowModel";

export { runTask } from "./TaskRowModel";

export { finishedTask } from "./TaskRowModel";

export { TAKEN_OVER_NOTICE } from "./TaskRowModel";

export { MISSING_NOTICE } from "./TaskRowModel";

export { TOOLS_NOTICE } from "./TaskRowModel";

export { reachNotice } from "./TaskRowModel";


export { PASTE_STATE_TEXT } from "./TaskRowModel";

export { pasteStateLine } from "./TaskRowModel";

export { isTypingPaste } from "./TaskRowModel";

export { createMinuteClock } from "./TaskRowModel";

export { formatTaskTime } from "./TaskRowModel";

export { AllowedNotice } from "./TaskRowModel";

export type { TaskItemRowProps } from "./TaskItemRow";

export { taskNewestRun } from "./TaskItemRow";

export { taskLiveRun } from "./TaskItemRow";

export { TaskItemRow } from "./TaskItemRow";
