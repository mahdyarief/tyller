import Checkout from "./Checkout";
import StartWait, { startReason } from "./StartWait";
import { writeClipboardText } from "@/core/textClipboard";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { MoreHorizontalIcon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";
import { agentName } from "./AgentSelect";
import { AttemptContext } from "./AttemptContext";
import ContinueBox from "./ContinueBox";
import { TaskDoneMeans } from "./TaskDoneMeans";
import { TaskNextAction } from "./TaskNextAction";
import { PasteText } from "./PasteText";
import StatusMenu, { MenuOpenWatcher, StatusText } from "./TaskStatus";
import WorkerHandoff, { MessageForm, OpenFileButton } from "./WorkerHandoff";
import type { Run, TaskItem, WorkerSession } from "./WorkerPanel";
import { DONE_STATES, pasteStateLine, isTypingPaste } from "./TaskRowModel";
import type { TaskRowData } from "./TaskRowModel";
import { createTaskItemRow } from "./taskItemRowState";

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
  const rowState: ReturnType<typeof createTaskItemRow> = createTaskItemRow(props);
  const { task, session, cancelBlocked, pickStatus, setStatusMenuOpen, title, meta, hasActions, setMoreMenuOpen, openTabId, newest, setNotCopied, writesNow, writes, setWriting, stopRun, stopWorker, move, canContinue, rowData, noteText, writing, asking, notCopied, ask, confirmCancel, setAsk, stopTarget, resultOpen, reportText, artifactPath, lastFinished, waitingBrief, onlyCopy, showViewResult, setResultOpen, reach } = rowState;

  return (
    <article
      ref={(el) => {
        rowState.rowRef = el;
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
                      {newest()?.canRetry ? "Retry in existing tab" : "Continue with a new worker"}
                    </MenuItem>
                  </Show>
                </>
              )}
            </DropdownMenu>
          </Show>
        </div>
        <TaskNextAction row={rowState} opened={props.opened} />
        <TaskDoneMeans text={props.opened ? task().doneMeans : undefined} />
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
      <Checkout session={session} value={task().checkout ?? newest()?.checkout} />
      <Show when={newest()?.byHand && newest()?.checkout?.branch && newest()?.tabId !== undefined}>
        <Button size="sm" variant="outline" onClick={() => {
          const tab = newest()?.tabId;
          if (tab !== undefined) session.focus(tab);
        }}>
          Open in worktree
        </Button>
      </Show>
      <StartWait run={newest()} task={task()} focus={session.focus} showButton={!props.opened || !!newest()?.brief} />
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
      <AttemptContext session={session} now={props.now} opened={props.opened} attempts={rowState.attempts()} note={noteText()} />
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
