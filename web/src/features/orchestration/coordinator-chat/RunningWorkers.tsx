import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { Popover } from "@/ui/popover";
import { ArrowUp01Icon } from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { agentName } from "../AgentSelect";
import { ConfirmStop } from "../ConfirmStop";
import { createMinuteClock, isTypingPaste } from "../TaskRowModel";
import type { Run, TaskItem, WorkerSession } from "../WorkerPanel";
import { quietWorker } from "../workerStatus";

function describe(run: Run, task?: TaskItem) {
  const starting = isTypingPaste(run) || run.status === "starting";
  const needs = task?.status === "needs_you" || quietWorker(run, task) ||
    run.recipient === "person" || (run.status === "question" && run.recipient !== "coordinator") ||
    (run.status === "waiting_paste" && !starting);
  const waiting = !needs && !starting && (run.recipient === "coordinator" ||
    run.status === "waiting" || task?.status === "waiting" ||
    (run.wait && run.wait.reason !== "clear"));
  const state = needs ? "Needs you" : starting ? "Starting" :
    run.recipient === "coordinator" ? "Waiting for Coordinator" : waiting ? "Waiting for input" : "Running";
  return { run, task, needs, state, waiting, start: run.startedAt ?? run.updatedAt };
}

function workers(session?: WorkerSession) {
  // The host scopes child to this Space and Coordinator. A report can still be progress.
  const runs = session?.runs?.().filter(run => run.child && !run.complete && !run.free &&
    ["starting", "waiting_paste", "running", "reported", "question", "waiting"].includes(run.status));
  if (!runs?.length) return [];
  const tasks = new Map<string, TaskItem>();
  for (const task of session?.catalog()?.tasks ?? []) {
    const id = task.runs?.at(-1);
    if (id && task.id > (tasks.get(id)?.id ?? -1)) tasks.set(id, task);
  }
  return runs.map(run => describe(run, tasks.get(run.runId)))
    .sort((a, b) => Number(b.needs) - Number(a.needs) || (a.start ?? Infinity) - (b.start ?? Infinity));
}

function elapsed(start: number | undefined, now: number) {
  if (start == null) return "";
  const minutes = Math.max(0, Math.floor((now - start) / 60000));
  if (minutes < 1) return " · <1m";
  if (minutes < 60) return ` · ${minutes}m`;
  return ` · ${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}

function WorkerList(props: {
  session: WorkerSession;
  rows: ReturnType<typeof workers>;
  /** The chat column. The list is never wider. */
  column: HTMLElement;
  /** Told the height of the open list, and 0 when it closes. */
  reserve(height: number): void;
  close(): void;
}) {
  const session = props.session;
  let list!: HTMLFieldSetElement;
  const [width, setWidth] = createSignal(props.column.clientWidth);
  onSettled(() => {
    const { column, reserve } = props;
    const panel = list.closest<HTMLElement>("[role=dialog]");
    if (!panel || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      setWidth(column.clientWidth);
      reserve(panel.offsetHeight);
    });
    observer.observe(panel);
    observer.observe(column);
    return () => {
      observer.disconnect();
      reserve(0);
    };
  });
  const now = createMinuteClock();
  onCleanup(() => session.setConfirmStop(undefined));
  return (
    <fieldset ref={list} aria-label="Workers" style={{ width: `min(27.5rem, ${width()}px - 0.5rem)` }} class="min-w-0 pointer-coarse:[&_button]:min-h-11" onKeyDown={event => {
      if (event.key === "Escape") {
        event.preventDefault();
        props.close();
        return;
      }
      if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
      event.preventDefault();
      const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLElement>("[data-worker]"));
      const index = buttons.findIndex(button => button.parentElement?.contains(event.target));
      buttons[(index + (event.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length]?.focus();
    }}>
      <For each={props.rows} keyed={item => item.run.runId}>
        {item => {
          const run = () => item().run;
          const title = () => item().task?.title.trim() || run().title?.trim() || agentName(run().provider || run().tabName);
          const detail = () => item().state === "Running"
            ? `Running${elapsed(item().start, now())}` : item().state;
          function open() {
            const { task, run } = item();
            props.close();
            if (run.tabId != null && !session.catalog()?.ended?.some(end => end.tabId === run.tabId))
              session.focus(run.tabId);
            else if (task) session.props.openChatTask?.(task.id);
          }
          return (
            <div class="flex flex-wrap items-center gap-1 rounded-md py-1 hover:bg-koma-active pointer-coarse:py-0">
              <Button data-worker="" aria-label={`${title()} ${detail()}`} variant="ghost" class="min-w-0 flex-1 justify-start gap-3 px-2" onClick={open}>
                <span class="relative shrink-0">
                  <AgentGlyph agent={run().provider ?? ""} size={18} />
                  <span class={`absolute -right-1 -bottom-1 size-2 rounded-full ring-2 ring-popover ${item().needs ? "bg-amber-600 dark:bg-amber-400" : item().waiting ? "bg-koma-dim" : "bg-koma-accent"}`} />
                </span>
                <span class="truncate" title={title()}>{title()}</span>
                <span class={`ml-auto font-normal ${item().needs ? "text-amber-600 dark:text-amber-400" : "text-koma-dim"}`}>
                  {detail()}
                </span>
              </Button>
              <Show when={run().canStop}>
                <Button size="icon" variant="ghost" class="pointer-coarse:size-11 hover:text-destructive"
                  aria-label={`Stop ${title()}`} disabled={session.busy()}
                  onClick={() => {
                    const { runId, tabName, provider, revision } = run();
                    session.setConfirmStop({ runId, tabName, provider, revision });
                  }}>
                  <span class="size-2 rounded-[1px] bg-current" />
                </Button>
                <Show when={session.confirmStop()?.runId === run().runId}>
                  <div class="w-full p-2"><ConfirmStop small session={session} target={session.confirmStop()} /></div>
                </Show>
              </Show>
            </div>
          );
        }}
      </For>
    </fieldset>
  );
}

export function RunningWorkers(props: { session?: WorkerSession }) {
  const rows = createMemo(() => workers(props.session));
  const needs = createMemo(() => rows().filter(row => row.needs).length);
  const label = () => rows().length + (rows().length === 1 ? " worker" : " workers") +
    (needs() ? ` · ${needs()} ${needs() === 1 ? "needs" : "need"} you` : "");
  let column!: HTMLDivElement;
  const [height, reserve] = createSignal(0);
  return (
    <Show keyed when={rows().length > 0 && props.session}>
      {session => (
        // The chat above gives way to the open list instead of lying under it.
        <div ref={column} class="mx-auto w-full max-w-3xl shrink-0"
          style={{ "padding-top": height() ? `min(${height()}px + 0.5rem, 40dvh)` : undefined }}>
          <Popover side="top" label="Active workers" initialFocus="[data-worker]"
            class="w-auto p-1 text-xs"
            trigger={({ id, open, toggle }) => (
              <Button data-running-workers="" variant="outline" aria-haspopup="dialog" aria-expanded={open() ? "true" : "false"} aria-controls={open() ? id : undefined}
                class={`bg-card px-3 shadow-sm pointer-coarse:h-11 ${needs() ? "text-amber-600 dark:text-amber-400" : ""}`}
                onClick={toggle}>
                {label()}<Icon aria-hidden="true" icon={ArrowUp01Icon} class={open() ? "rotate-180" : ""} />
              </Button>
            )}>
            {close => <WorkerList session={session} rows={rows()} column={column} reserve={reserve} close={close} />}
          </Popover>
        </div>
      )}
    </Show>
  );
}
