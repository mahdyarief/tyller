import type { WorkerAsk } from "@/core/bindings";
import { writeClipboardText } from "@/core/textClipboard";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { MenuItem } from "@/ui/menu-items";
import { ArrowRight01Icon } from "@hugeicons/core-free-icons";
import { createMemo, Show } from "solid-js";
import { AttemptContext } from "./AttemptContext";
import { ClampedText } from "./ClampedText";
import { ConfirmStop } from "./ConfirmStop";
import ContinueBox from "./ContinueBox";
import { AnswerDrafts } from "./coordinator-chat/AnswerDrafts";
import { OwnerQuestion, waiting } from "./coordinator-chat/OwnerQuestion";
import { MoreMenu } from "./MoreMenu";
import { PasteText } from "./PasteText";
import { startReason } from "./StartWait";
import { TaskCheckout } from "./TaskCheckout";
import { TaskFolds, TaskResult } from "./TaskDetail";
import { SummaryText, TaskPhases, TurnWait } from "./TaskFlow";
import { TaskLines } from "./TaskLines";
import { TaskLinks } from "./TaskLinks";
import { partsMeta } from "./TaskParts";
import type { TaskRowData } from "./TaskRowModel";
import { DONE_STATES, isTypingPaste, pasteStateLine } from "./TaskRowModel";
import StatusMenu, { StatusText } from "./TaskStatus";
import { createTaskItemRow } from "./taskItemRowState";
import type { TaskReview } from "./taskReviews";
import { MessageForm } from "./WorkerHandoff";
import type { Run, TaskItem, WorkerSession } from "./WorkerPanel";

export type TaskItemRowProps = {
  task: TaskItem;
  session: WorkerSession;
  review?: TaskReview;
  asked?: WorkerAsk;
  now?: number | (() => number);
  opened?: boolean;
  onToggleOpened?: () => void;
  onOpen?: () => void;
  onOpenTask?: (task: TaskItem) => void;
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
export function handedBrief(run: Run | undefined): Run | undefined {
  return run?.status === "running" && run.brief && run.tabId !== undefined
    ? run
    : undefined;
}

/** Called inside the click: browsers refuse a later copy. */
export function copyBrief(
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
  return taskNewestRun(
    task,
    runs.filter((run) => !DONE_STATES.has(run.status)),
  );
}

function action<T>(
  label: string | (() => string),
  target: () => T | undefined,
  select: (item: T) => void,
) {
  return (
    <Show when={target() !== undefined}>
      <MenuItem
        class="min-h-7 py-0 text-xs max-sm:min-h-11 pointer-coarse:min-h-11"
        onSelect={() => {
          const item = target();
          if (item !== undefined) select(item);
        }}
      >
        {typeof label === "string" ? label : label()}
      </MenuItem>
    </Show>
  );
}

const EDGES = {
  needs_you: "border-amber-500/50 border-l-2 border-l-amber-500",
  failed: "border-destructive/40 border-l-2 border-l-destructive",
  none: "border-koma-border",
};
const TONES = { needs_you: "plain", failed: "failed", none: "dim" } as const;

export function TaskItemRow(props: TaskItemRowProps) {
  const rowState: ReturnType<typeof createTaskItemRow> =
    createTaskItemRow(props);
  const {
    task,
    session,
    cancelBlocked,
    pickStatus,
    setStatusMenuOpen,
    title,
    hasActions,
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
    writing,
    asking,
    notCopied,
    ask,
    confirmCancel,
    setAsk,
    stopTarget,
    waitingBrief,
    reach,
  } = rowState;
  const meta = () => partsMeta(rowState.meta(), session, task(), props.opened);
  const reasons = createMemo(() => {
    const workerQuestion = asking()?.report;
    if (waiting(task()) && workerQuestion)
      return [`${asking()?.tabName}: ${workerQuestion}`];
    return rowState.reasons().filter((line) => line !== task().summary?.done);
  });
  const heading = () => (
    <strong
      data-task-title
      class={`w-full text-[0.9375rem]/5 text-koma-fg [overflow-wrap:anywhere] ${rowState.closed() ? "font-medium" : "font-semibold"} ${props.opened ? "" : "line-clamp-2"}`}
      title={title()}
    >
      {title()}
    </strong>
  );

  return (
    <article
      ref={(el) => {
        rowState.rowRef = el;
      }}
      data-task-id={task().id}
      data-accent={rowState.accent()}
      class={`agents-task-card min-w-0 scroll-mt-10 rounded-md border px-2.5 py-2 ${
        rowState.closed() && !props.opened ? "text-koma-dim" : "bg-koma-bg"
      } ${EDGES[rowState.accent() ?? "none"]}`}
    >
      <div class="agents-task-head min-w-0">
        <Show
          when={rowState.hasDetail() || task().phases?.length || props.opened}
          fallback={
            <div class="agents-task-title flex flex-col">{heading()}</div>
          }
        >
          <button
            type="button"
            class="agents-task-title flex gap-x-1"
            aria-expanded={props.opened ? "true" : "false"}
            onClick={() => props.onToggleOpened?.()}
          >
            <Icon
              icon={ArrowRight01Icon}
              size={13}
              class="mt-1 shrink-0 text-koma-dim"
            />
            {heading()}
          </button>
        </Show>
        <div class="flex items-start gap-1">
          <Show
            when={session.catalog()?.canSetStatus === true}
            fallback={
              <span class="flex min-h-7 items-center">
                <StatusText status={task().status} label={rowState.pill()} />
              </span>
            }
          >
            <StatusMenu
              task={task()}
              pill={rowState.pill()}
              disabled={session.busy()}
              cancelBlocked={cancelBlocked()}
              onPick={pickStatus}
              onOpenChange={setStatusMenuOpen}
            />
          </Show>
          <Show when={hasActions()}>
            <MoreMenu
              title={title()}
              disabled={session.busy()}
              onOpenChange={setMoreMenuOpen}
            >
              {() => (
                <>
                  {action(
                    "View result",
                    () => (rowState.showsResult() ? true : undefined),
                    rowState.reviewResult,
                  )}
                  {action(
                    "Comment",
                    () => (rowState.canComment() ? true : undefined),
                    rowState.comment,
                  )}
                  {action("Open tab", openTabId, session.focus)}
                  {action(
                    "Copy & open tab",
                    () => handedBrief(newest()),
                    (run) => copyBrief(run, session.focus, setNotCopied),
                  )}
                  {action(
                    "Message",
                    () => (writesNow() ? undefined : writes()),
                    (run) => setWriting(run.runId),
                  )}
                  {action("Stop worker", stopRun, stopWorker)}
                  {action(
                    "Mark as reported",
                    () => (newest()?.canReport ? newest() : undefined),
                    (run) => move("markReported", run),
                  )}
                  {action(
                    "Take over",
                    () => (newest()?.canTakeover ? newest() : undefined),
                    (run) => move("takeover", run),
                  )}
                  {action(
                    "Return to coordinator",
                    () => (newest()?.canReturn ? newest() : undefined),
                    (run) => move("returnRun", run),
                  )}
                  {action(
                    rowState.continueLabel,
                    () => (canContinue() ? true : undefined),
                    () => props.onContinue?.(rowData()),
                  )}
                  <Show when={rowState.canComment()}>
                    <Show
                      when={task().snoozedUntil}
                      fallback={
                        <>
                          {action(
                            "Snooze until tomorrow",
                            () => 1,
                            rowState.snooze,
                          )}
                          {action(
                            "Snooze for a week",
                            () => 7,
                            rowState.snooze,
                          )}
                        </>
                      }
                    >
                      {action("End snooze", () => 0, rowState.snooze)}
                    </Show>
                  </Show>
                  {action(
                    "Cancel task",
                    () => (rowState.canCancel() ? true : undefined),
                    () => pickStatus("canceled"),
                  )}
                </>
              )}
            </MoreMenu>
          </Show>
        </div>
      </div>
      <AnswerDrafts scope={session.scope} task={task()} />
      <Show when={waiting(task())}>
        <OwnerQuestion
          inline
          place={session.props.rules}
          scope={session.scope}
          task={task()}
          disabled={!session.catalog()?.canSetStatus}
        />
      </Show>
      <Show when={!props.opened && task().summary?.done}>
        {(result) => (
          <ClampedText class="text-sm text-koma-fg" text={result()} />
        )}
      </Show>
      <Show when={props.opened && task().summary}>
        {(summary) => <SummaryText task={task()} summary={summary()} />}
      </Show>
      <TaskPhases
        task={task()}
        space={session.scope?.spaceId}
        compact={!props.opened}
      />
      <TaskLines
        meta={
          <>
            <Show when={rowState.provider()}>
              {(provider) => (
                <AgentGlyph agent={provider()} size={12} class="shrink-0" />
              )}
            </Show>
            <span class="min-w-0 wrap-anywhere">{meta()}</span>
          </>
        }
        reason={reasons()[0]}
        more={reasons().slice(1).join("\n")}
        tone={
          props.opened && !rowState.accent()
            ? "plain"
            : TONES[rowState.accent() ?? "none"]
        }
        full={props.opened || !!asking() || !!rowState.accent()}
        live={!!props.review?.note || !!startReason(newest(), task(), newest()?.runId)}
        step={rowState.step()}
      />
      <TurnWait at={task().turnAt} />
      <Show when={!rowState.closed() && reach()}>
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
      <Show when={writesNow()}>
        {(run) => (
          <div class="min-w-0">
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
          notCopied() &&
          (handedBrief(newest()) ??
            (props.opened || !waitingBrief() ? undefined : newest()))
        }
      >
        {(run) => (
          <div class="flex min-w-0 flex-col items-start gap-1">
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
        <div class="min-w-0">
          <Show when={session.continuing()?.member.retryOf}>
            <p class="break-words">
              Retry in existing tab. Start ends the previous process and keeps
              its failed result in Previous attempts.
            </p>
          </Show>
          <ContinueBox session={session} canStart={canContinue()} />
        </div>
      </Show>
      <Show when={ask()}>
        {(pending) => (
          <div
            role="group"
            aria-label="Confirm cancel task"
            class="flex flex-col gap-2 border-l-2 border-destructive pl-2 text-xs"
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
      <ConfirmStop small session={session} target={stopTarget()} />
      <Show
        when={
          props.opened &&
          newest()?.status === "waiting_paste" &&
          newest()?.brief
            ? newest()
            : undefined
        }
      >
        {(run) => (
          <div class="flex min-w-0 flex-col items-start gap-1">
            <Show
              when={
                !startReason(run(), task(), run().runId) &&
                pasteStateLine(run().pasteState)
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
            <PasteText
              text={run().brief!}
              tabId={run().tabId}
              focus={session.focus}
              typing={isTypingPaste(run())}
            />
          </div>
        )}
      </Show>
      <TaskResult row={rowState} />
      <TaskLinks
        short={!props.opened}
        task={task()}
        folder={session.worktreeRoot()}
      />
      <TaskCheckout row={rowState} opened={props.opened} />
      <Show
        when={props.opened}
        fallback={
          <Show when={!rowState.reasons().length}>
            <AttemptContext attempts={rowState.attempts()} />
          </Show>
        }
      >
        <Show
          when={
            !task().activity && task().decision?.answer
              ? task().decision
              : undefined
          }
        >
          {(asked) => (
            <p class="min-w-0 break-words text-koma-dim">
              {asked().question} Your answer: {asked().answer}
            </p>
          )}
        </Show>
        <TaskFolds row={rowState} openTask={props.onOpenTask} />
      </Show>
    </article>
  );
}
