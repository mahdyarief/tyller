import { defaultStorage } from "@/core/defaultStorage";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, Show } from "solid-js";
import type { Attention } from "./board/boardRequests";
import { taskLiveRun, taskNewestRun } from "./TaskItemRow";
import { pickSuggestions, rankSuggestions, type SuggestionSource } from "./taskSuggestions";
import type { Run, TaskItem, WorkerSession } from "./WorkerPanel";
import { REVIEW, waitingLabel } from "./waitingLabel";

const STORE = "tyller.tasks.dismissed";

/** Dismissed keys by Space. They hold numbers and ids, never a title. */
function readDismissed(): Record<string, string[]> {
  try {
    const value = JSON.parse(defaultStorage()?.getItem(STORE) ?? "{}");
    return value && typeof value === "object" ? value : {};
  } catch {
    return {};
  }
}

function attentionOf(task: TaskItem, run?: Run, ended?: string): Attention | undefined {
  if (task.reason) return task.reason;
  if (task.status === "needs_you") return "asked";
  return waitingLabel(task, run, ended) === REVIEW ? "review" : undefined;
}

/** What a dismissal of this reason is about. */
function evidenceOf(session: WorkerSession, task: TaskItem, attention?: Attention) {
  const mine = (id: string) => task.runs?.includes(id);
  switch (attention) {
    case "question":
      return session.runs()
        .filter((run) => run.status === "question" && mine(run.runId))
        .map((run) => `${run.runId}:${run.questionRevision ?? run.revision}`).join();
    case "approval":
      return session.catalog()?.proposals
        ?.filter((item) => item.member?.task === task.id).map((item) => item.id).join();
    case "stop":
      return session.catalog()?.stops
        ?.filter((item) => mine(item.runId)).map((item) => item.id).join();
    case "review":
      return task.runs?.at(-1);
  }
}

function sourceOf(session: WorkerSession, task: TaskItem): SuggestionSource {
  const run = taskNewestRun(task, session.runs());
  const live = taskLiveRun(task, session.runs());
  const ended = session.catalog()?.finished?.find((item) => item.taskId === task.runs?.at(-1));
  const attention = attentionOf(task, run, ended?.state);
  return {
    space: session.scope.spaceId,
    task,
    attention,
    // A run in an unknown state may still work.
    active: (!!live && !live.complete) || run?.status === "unknown",
    evidence: evidenceOf(session, task, attention),
  };
}

/** What to look at next. It only opens a task; it never starts or changes one. */
export function TaskSuggestions(props: { session: WorkerSession; onOpen: (task: TaskItem) => void }) {
  let box: HTMLElement | undefined;
  const space = () => props.session.scope.spaceId;
  const [dismissed, setDismissed] = createSignal(readDismissed());
  // After a failed read the list may be old, or no longer allowed.
  const ranked = createMemo(() =>
    props.session.error()
      ? []
      : rankSuggestions((props.session.catalog()?.tasks ?? []).map((task) => sourceOf(props.session, task)), Date.now()));
  const shown = () => pickSuggestions(ranked(), dismissed()[space()] ?? []);
  function dismiss(key: string) {
    const saved = readDismissed();
    const current = ranked().map((item) => item.key);
    // Keys of an earlier revision can never match again.
    const next = { ...saved, [space()]: [...(dismissed()[space()] ?? []).filter((old) => current.includes(old)), key] };
    setDismissed(next);
    try {
      defaultStorage()?.setItem(STORE, JSON.stringify(next));
    } catch {
      // It stays dismissed until this panel closes.
    }
    const page = box?.parentElement;
    setTimeout(() => (box?.isConnected ? box : page)?.querySelector("button")?.focus());
  }
  return (
    <Show when={shown().length > 0}>
      <section
        ref={(el) => {
          box = el;
        }}
        aria-label="Suggestions"
        class="min-w-0 rounded-md border border-koma-border px-2.5 py-1.5 [font-family:system-ui,sans-serif]"
      >
        <p class="text-[11px] font-semibold text-koma-dim">Suggested next</p>
        <ul>
          <For each={shown()} keyed={(item) => item.key}>
            {(item) => {
              const name = () => `#${item().task.id} ${item().task.title}`;
              return (
                <li class="flex min-h-9 min-w-0 items-center gap-2 pointer-coarse:min-h-11">
                  <div class="min-w-0 flex-1">
                    <p class="truncate text-xs text-koma-fg" title={name()}>{name()}</p>
                    <p class="truncate text-[11px] text-koma-dim">{item().why}</p>
                  </div>
                  <Button size="sm" variant="ghost" aria-label={`Open ${name()}`} onClick={() => props.onOpen(item().task as TaskItem)}>
                    Open
                  </Button>
                  <Button size="icon-sm" variant="ghost" aria-label={`Dismiss ${name()}`} onClick={() => dismiss(item().key)}>
                    <Icon icon={Cancel01Icon} aria-hidden="true" />
                  </Button>
                </li>
              );
            }}
          </For>
        </ul>
      </section>
    </Show>
  );
}
