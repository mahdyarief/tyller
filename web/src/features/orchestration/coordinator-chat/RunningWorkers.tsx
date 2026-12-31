import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Popover } from "@/ui/popover";
import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { agentName } from "../AgentSelect";
import { ConfirmStop } from "../ConfirmStop";
import { createMinuteClock, currentRunId, isTypingPaste } from "../TaskRowModel";
import type { Run, TaskItem, WorkerSession } from "../WorkerPanel";
import { StatusCount } from "./StatusCount";

function describe(run: Run, task?: TaskItem) {
  const starting = isTypingPaste(run) || run.status === "starting";
  const needs = task?.status === "needs_you" ||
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
    const id = currentRunId(
      task.runs,
      session?.runs() ?? [],
      session?.catalog()?.finished ?? [],
    );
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
  /** The width of the chat. The list is never wider. */
  width: number;
  close(): void;
}) {
  const session = props.session;
  const now = createMinuteClock();
  onCleanup(() => session.setConfirmStop(undefined));
  return (
    <fieldset aria-label="Workers" style={{ width: `min(27.5rem, ${props.width}px - 0.5rem)` }} class="min-w-0 pointer-coarse:[&_button]:min-h-11" onKeyDown={event => {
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
          const state = () => item().state === "Running"
            ? `Running${elapsed(item().start, now())}` : item().state;
          const detail = () => [run().account, state()].filter(Boolean).join(" · ");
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
  const [width, setWidth] = createSignal(0);
  return (
    <Show keyed when={rows().length > 0 && props.session}>
      {session => (
        <Popover label="Active workers" initialFocus="[data-worker]" class="w-auto max-w-[calc(100vw-1rem)] p-1 text-xs"
          trigger={({ id, open, toggle }) => (
            <StatusCount id={id} open={open()} class={`shrink-0 ${needs() ? "text-amber-600 dark:text-amber-400" : "text-koma-dim"}`}
              toggle={event => {
                setWidth(event.currentTarget.closest("header")?.clientWidth ?? 0);
                toggle(event);
              }}>
              {label()}
            </StatusCount>
          )}>
          {close => <WorkerList session={session} rows={rows()} width={width()} close={close} />}
        </Popover>
      )}
    </Show>
  );
}
