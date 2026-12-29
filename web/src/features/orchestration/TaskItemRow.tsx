import type { WorkerAsk } from "@/core/bindings";
import { writeClipboardText } from "@/core/textClipboard";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { Icon } from "@/ui/icon";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { MoreHorizontalIcon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";
import { AttemptContext } from "./AttemptContext";
import Checkout from "./Checkout";
import { ClampedText } from "./ClampedText";
import { ConfirmStop } from "./ConfirmStop";
import ContinueBox from "./ContinueBox";
import { OwnerQuestion, waiting } from "./coordinator-chat/OwnerQuestion";
import { MarkReported } from "./MarkReported";
import { PasteText } from "./PasteText";
import { ReviewAction } from "./ReviewAction";
import StartWait, { startReason } from "./StartWait";
import { TaskDoneMeans } from "./TaskDoneMeans";
import { TaskLinks } from "./TaskLinks";
import { TaskNextAction } from "./TaskNextAction";
import type { TaskRowData } from "./TaskRowModel";
import { DONE_STATES, isTypingPaste, pasteStateLine } from "./TaskRowModel";
import StatusMenu, { MenuOpenWatcher, StatusText } from "./TaskStatus";
import { type Tell, TellCoordinator } from "./TellCoordinator";
import { createTaskItemRow } from "./taskItemRowState";
import type { TaskReview } from "./taskReviews";
import WorkerHandoff, { MessageForm, OpenFileButton } from "./WorkerHandoff";
import type { Run, TaskItem, WorkerSession } from "./WorkerPanel";
import { awaitingReview } from "./waitingLabel";

export type TaskItemRowProps = {
  task: TaskItem;
  session: WorkerSession;
  review?: TaskReview;
  asked?: WorkerAsk;
  tell?: Tell;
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
  return taskNewestRun(task, runs.filter(run => !DONE_STATES.has(run.status)));
}

function action<T>(label: string | (() => string), target: () => T | undefined, select: (item: T) => void) {
  return (
    <Show when={target() !== undefined}>
      <MenuItem class="min-h-7 py-0 text-xs" onSelect={() => {
        const item = target();
        if (item !== undefined) select(item);
      }}>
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
const NOTES = {
  needs_you: "text-amber-900 dark:text-amber-200",
  failed: "text-destructive",
  none: "text-koma-dim",
};

export function TaskItemRow(props: TaskItemRowProps) {
  const rowState: ReturnType<typeof createTaskItemRow> = createTaskItemRow(props);
  const { task, session, cancelBlocked, pickStatus, setStatusMenuOpen, title, meta, hasActions, setMoreMenuOpen, openTabId, newest, setNotCopied, writesNow, writes, setWriting, stopRun, stopWorker, move, canContinue, rowData, noteText, writing, asking, notCopied, ask, confirmCancel, setAsk, stopTarget, resultOpen, reportText, artifactPath, lastFinished, waitingBrief, showViewResult, setResultOpen, reach } = rowState;

  return (
    <article
      ref={(el) => {
        rowState.rowRef = el;
      }}
      data-task-id={task().id}
      data-accent={rowState.accent()}
      class={`agents-task-card min-w-0 scroll-mt-10 rounded-md border px-2.5 py-2 ${
        rowState.closed() ? "text-koma-dim" : "bg-koma-bg"
      } ${EDGES[rowState.accent() ?? "none"]}`}
    >
      <div class="agents-task-head min-w-0">
        <button
          type="button"
          class="agents-task-title flex flex-col"
          aria-expanded={props.opened ? "true" : "false"}
          onClick={() => props.onToggleOpened?.()}
        >
          <strong
            data-task-title
            class={`w-full text-[13px] [overflow-wrap:anywhere] ${rowState.closed() ? "font-medium" : "font-semibold"} ${props.opened ? "" : "line-clamp-2"}`}
            title={title()}
          >
            {title()}
          </strong>
        </button>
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
                  {action("View result", () => !props.opened && rowState.primary() && showViewResult() ? true : undefined, rowState.reviewResult)}
                  {action("Message Coordinator", () => rowState.canTell() ? true : undefined, () => rowState.setTelling(true))}
                  {action("Open tab", openTabId, session.focus)}
                  {action("Copy & open tab", () => handedBrief(newest()), run => copyBrief(run, session.focus, setNotCopied))}
                  {action("Message", () => writesNow() ? undefined : writes(), run => setWriting(run.runId))}
                  {action("Stop worker", stopRun, stopWorker)}
                  {action("Mark as reported", () => newest()?.canReport ? newest() : undefined, run => move("markReported", run))}
                  {action("Take over", () => newest()?.canTakeover ? newest() : undefined, run => move("takeover", run))}
                  {action("Return to coordinator", () => newest()?.canReturn ? newest() : undefined, run => move("returnRun", run))}
                  {action(rowState.continueLabel,
                    () => canContinue() ? true : undefined, () => props.onContinue?.(rowData()))}
                </>
              )}
            </DropdownMenu>
          </Show>
        </div>
      </div>
      <p data-task-meta class="flex min-w-0 items-center gap-1.5 text-[11px] text-koma-dim" title={meta()}>
        <Show when={rowState.provider()}>
          {(provider) => <AgentGlyph agent={provider()} size={12} class="shrink-0" />}
        </Show>
        <span class="truncate">{meta()}</span>
      </p>
      <TaskDoneMeans text={props.opened ? task().doneMeans : undefined} />
      <Show when={!waiting(task()) && !(props.review?.note && awaitingReview(task())) && noteText()}>
        {(text) => (
          <ClampedText
            data-task-note=""
            text={text()}
            class={NOTES[rowState.accent() ?? "none"]}
          />
        )}
      </Show>
      <TaskLinks short={!props.opened} task={task()} folder={session.worktreeRoot()} />
      <Show when={task().status === "done" && (task().checked || task().decision?.closed)}>
        <p class="text-[11px]">{task().checked ? "Checked by Coordinator" : "Confirmed by you"}</p>
      </Show>
      <Show when={waiting(task())}>
        <OwnerQuestion inline scope={session.scope} task={task()} disabled={!session.catalog()?.canSetStatus} />
      </Show>
      <Show when={(props.opened || rowState.checkoutWarning()) && rowState.checkoutLine()}>
        {(line) => (
          <Disclosure
            open={rowState.checkoutWarning()}
            class="min-w-0 text-koma-dim"
            summary={<span class="block truncate text-[11px]" title={line()}>{line()}</span>}
          >
            <Checkout session={session} value={rowState.checkout()} />
          </Disclosure>
        )}
      </Show>
      <StartWait run={newest()} task={task()} focus={session.focus} showButton={!props.opened || !!newest()?.brief} />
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
      <Show when={notCopied() && handedBrief(newest())}>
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
            <p class="break-words">Retry in existing tab. Start ends the previous process and keeps its failed result in Previous attempts.</p>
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
      <Show when={props.opened}>
        <div class="flex min-w-0 flex-col gap-2">
          <Show when={resultOpen()}>
            <Show when={!asking() && reportText()}>
              {(report) => (
                <div class="flex min-w-0 flex-col border-l-2 border-koma-border pl-2">
                  <ClampedText text={report()} />
                </div>
              )}
            </Show>
          </Show>
          <Show when={newest()}>
            {(run) => (
              <Show when={run().status === "waiting_paste" && run().brief}>
                <div class="flex min-w-0 flex-col items-start gap-1">
                  <Show when={!startReason(run(), task()) && pasteStateLine(run().pasteState)}>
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
      <AttemptContext session={session} now={props.now} opened={props.opened} attempts={rowState.attempts()} note={noteText()} asked={props.asked} decision={task().decision} />
      <Show when={reach()}>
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
      <div class="flex min-w-0 flex-wrap items-center gap-2 [&:not(:has(span,button))]:hidden">
        <Show when={!waiting(task())}>
          <MarkReported run={props.review ? undefined : newest()} disabled={session.busy()} mark={run => move("markReported", run)} />
          <ReviewAction review={props.review} />
          <TaskNextAction row={rowState} review={props.review} opened={props.opened} />
          <Show when={!writes() && !asking()}>
            <TellCoordinator title={title()} tell={props.tell} open={rowState.telling()} onClose={rowState.endTelling} />
          </Show>
        </Show>
        <Show when={newest()?.byHand && newest()?.checkout?.branch && newest()?.tabId !== undefined}>
          <Button size="sm" variant="outline" onClick={() => {
            const tab = newest()?.tabId;
            if (tab !== undefined) session.focus(tab);
          }}>
            Open in worktree
          </Button>
        </Show>
        <Show
          when={
            props.opened &&
            !rowState.primary() &&
            newest()?.tabId !== undefined &&
            !(waitingBrief() && newest()?.brief)
          }
        >
          <Button
            size="sm"
            variant="outline"
            onClick={() => {
              const tabId = newest()?.tabId;
              if (tabId !== undefined) session.focus(tabId);
            }}
          >
            Open tab
          </Button>
        </Show>
        <Show when={props.opened && !rowState.primary() && showViewResult()}>
          <Button
            size="sm"
            variant="outline"
            onClick={() => setResultOpen((value) => !value)}
          >
            View result
          </Button>
        </Show>
      </div>
    </article>
  );
}
