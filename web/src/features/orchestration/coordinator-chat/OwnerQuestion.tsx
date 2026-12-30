import { Button } from "@/ui/button";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { createMemo, createSignal, For, Loading, lazy, Show } from "solid-js";
import type { RulesPlace } from "../rules";
import { PlanText } from "../TaskFlow";
import type { WorkerSession } from "../WorkerPanel";
import type { TaskItem } from "../workerSessionModel";
import { chatRequest } from "./chatRequest";
import type { HistoryEntry } from "./history";
import type { TaskMessage } from "./TaskComposer";

const TaskComposer = lazy(() => import("./TaskComposer"));
const GONE = "Question changed or already answered. Check Tasks.";
const gone = (e: unknown) => /changed|already answered|stale_context/.test(String(e)) ? GONE : undefined;

const ROW = "h-auto min-h-7 w-full justify-start whitespace-normal rounded-none py-1 text-left max-sm:min-h-11";

type Scope = Parameters<typeof chatRequest>[0];
export const waiting = (t: TaskItem) =>
  t.status === "needs_you" && !!t.decision && !t.decision.answer;

/** Focuses the question, not a choice: a held Enter must not answer it. */
export function showQuestion(question?: HTMLElement | null) {
  question?.scrollIntoView?.({ block: "nearest" });
  question?.focus({ preventScroll: true });
}

export function OwnerQuestion(props: {
  task: TaskItem;
  scope: Scope;
  disabled?: boolean;
  inline?: boolean;
  place?: RulesPlace;
}) {
  return (
    <Show keyed when={props.task.decision?.revision}>
      {(_revision: number) => <Answer {...props} />}
    </Show>
  );
}

function Answer(props: {
  task: TaskItem;
  scope: Scope;
  inline?: boolean;
  disabled?: boolean;
  place?: RulesPlace;
}) {
  const [field, open] = createSignal<"" | "changes" | "other">("");
  let choices: HTMLDivElement | undefined;
  let section: HTMLElement | undefined;
  const [busy, sending] = createSignal(false);
  const [error, fail] = createSignal("");
  const [sent, accepted] = createSignal("");
  const decision = () => props.task.decision;
  // Only the host recommends. A place in the list never does.
  const best = () => decision()?.recommended;
  const ordered = () => {
    const all = decision()?.choices ?? [];
    const first = all.filter((choice) => choice === best());
    return [...first, ...all.filter((choice) => choice !== best())];
  };
  // Read from the host's own order, before the recommended choice moves first.
  const closes = (choice: string) => {
    const d = decision();
    if (d?.confirm) return choice === d.choices[0];
    return !!d?.next && choice === d.choices.at(-1);
  };
  const typing = () => !!field() || !ordered().length;
  const disabled = () => props.disabled || busy();
  let pending = false;
  async function answer(text: string, close: boolean, message?: TaskMessage) {
    const result = await chatRequest(props.scope, {
      kind: "answerTask",
      task: props.task.id,
      revision: props.task.revision,
      text: close ? "" : text,
      close,
      ...(message?.images ? { images: message.images, choiceRevision: message.choiceRevision } : {}),
    });
    // The host also settles some choices alone, without a turn.
    if (result.kind !== "changed" && (close || result.kind !== "accepted")) throw Error();
    // In the task list the next open question follows, else the first one.
    const asked = [...(section?.closest('[role="list"]')?.querySelectorAll<HTMLElement>("[data-owner-question]") ?? [])];
    const next = asked[asked.indexOf(section!) + 1] ?? asked[0];
    accepted(text);
    if (next !== section) showQuestion(next);
  }
  async function send(value: string, close = false) {
    if (pending || disabled()) return;
    pending = true;
    sending(true);
    fail("");
    try {
      await answer(value, close);
    } catch (e) {
      pending = false;
      sending(false);
      fail(gone(e) ?? "Check Tasks and try again.");
    }
  }
  return (
    <Show
      when={!sent()}
      fallback={<p class="truncate text-koma-dim">You · {sent()}</p>}
    >
      <section
        ref={section}
        data-owner-question={props.task.id}
        tabindex={-1}
        aria-label="Needs you"
        class={`owner-question flex flex-col ${props.inline ? "" : "rounded-xl border border-koma-border bg-card p-3"}`}
      >
        <Show when={!props.inline}>
          <div class="flex items-center gap-2 text-xs">
            <strong class="shrink-0 text-amber-800 dark:text-amber-300">
              Needs you
            </strong>
            <span class="truncate text-koma-dim">
              #{props.task.id} · {props.task.title}
            </span>
          </div>
        </Show>
        <p class="text-koma-dim">{props.task.note}</p>
        <Show when={props.task.plan?.approved === false && props.task.plan}>
          {(plan) => <PlanText plan={plan()} doneMeans={props.task.doneMeans} />}
        </Show>
        <strong class="text-sm">{decision()?.question}</strong>
        <Show when={!typing()}>
          <div ref={choices} class="owner-choices">
            <For each={ordered()}>
              {(choice) => (
                <Button
                  class={ROW}
                  disabled={disabled()}
                  variant="ghost"
                  onClick={() =>
                    decision()?.confirm && !closes(choice)
                      ? open("changes")
                      : void send(choice, closes(choice))
                  }
                >
                  {choice}
                  <Show when={choice === best()}>
                    <span class="ml-auto shrink-0 pl-3 text-[11px] text-koma-dim">Recommended</span>
                  </Show>
                </Button>
              )}
            </For>
            <Button
              class={ROW}
              disabled={disabled()}
              variant="ghost"
              onClick={() => open("other")}
            >
              Other
            </Button>
          </div>
        </Show>
        <Show when={typing()}>
          <Loading>
            <TaskComposer
              scope={props.scope}
              about={`answer/${props.task.id}/${decision()?.revision}`}
              label={field() === "changes" ? "Requested changes" : "Your answer"}
              placeholder={field() === "changes" ? "What should change?" : "Write your answer"}
              place={props.place}
              limit={2048}
              disabled={disabled()}
              focus={!!field()}
              refused={gone}
              send={(message) => answer(message.text, false, message)}
            />
          </Loading>
          <Show when={field()}>
            <Button
              class="self-start max-sm:min-h-11"
              variant="ghost"
              onClick={() => {
                open("");
                queueMicrotask(() => choices?.querySelector("button")?.focus());
              }}
            >
              Back
            </Button>
          </Show>
        </Show>
        <Show when={error()}>
          <p role="alert">{error()}</p>
        </Show>
      </section>
    </Show>
  );
}

export function ownerQuestions(
  scope: Scope,
  session: () => WorkerSession | undefined,
  rows: () => HistoryEntry[],
  log: () => HTMLElement | undefined,
  disabled: () => boolean,
) {
  const tasks = (): TaskItem[] => session()?.catalog?.()?.tasks ?? [];
  const open = createMemo(() => tasks().filter(waiting));
  const missing = createMemo(() => {
    const seen = new Set(
      rows().map((r) => r.ask && `${r.ask.task}/${r.ask.revision}`),
    );
    return open().filter((t) => !seen.has(`${t.id}/${t.decision?.revision}`));
  });
  // The longest wait first, as in the Needs you column of the Board.
  const oldest = createMemo(() =>
    [...open()].sort((a, b) => (a.updatedAt ?? a.createdAt ?? 0) - (b.updatedAt ?? b.createdAt ?? 0) || a.id - b.id),
  );
  const show = (task: TaskItem) => {
    const openTask = session()?.props?.openChatTask;
    if (openTask) openTask(task.id);
    else showQuestion(log()?.querySelector(`[data-owner-question="${task.id}"]`));
  };
  function Jump() {
    const label = () => `Needs you · ${open().length}`;
    const tone = "text-amber-800 dark:text-amber-300 max-sm:min-h-11";
    return (
      <Show when={open().length}>
        <Show
          when={open().length > 1}
          fallback={<Button variant="ghost" class={tone} onClick={() => show(open()[0])}>{label()}</Button>}
        >
          <DropdownMenu
            label="Needs you"
            align="end"
            class="w-max max-w-[min(22rem,calc(100vw-1rem))]"
            trigger={({ id, triggerId, open: shown, toggle, onKeyDown }) => (
              <Button
                id={triggerId}
                variant="ghost"
                class={tone}
                aria-haspopup="menu"
                aria-expanded={shown() ? "true" : "false"}
                aria-controls={shown() ? id : undefined}
                onClick={toggle}
                onKeyDown={onKeyDown}
              >
                {label()}
              </Button>
            )}
          >
            {() => (
              <For each={oldest()} keyed={(task) => task.id}>
                {(task) => (
                  <MenuItem class="pointer-coarse:min-h-11" title={task().title} onSelect={() => show(task())}>
                    <span class="shrink-0 text-koma-dim">#{task().id}</span>
                    <span class="truncate">{task().title}</span>
                  </MenuItem>
                )}
              </For>
            )}
          </DropdownMenu>
        </Show>
      </Show>
    );
  }
  const card = (task: () => TaskItem) => (
    <Show when={session()?.props?.openChatTask} fallback={<OwnerQuestion scope={scope} task={task()} disabled={disabled()} />}>
        <div data-owner-question={task().id} role="group" aria-label="Needs you" class="owner-question flex items-center">
          <strong class="shrink-0 text-xs text-amber-800 dark:text-amber-300">Needs you</strong>
          <span class="min-w-0 flex-1">{task().decision?.question}</span>
          <Button size="xs" variant="outline" class="max-sm:min-h-11" aria-label={`Open ${task().title}`} onClick={() => session()?.props.openChatTask?.(task().id)}>
            Open
          </Button>
        </div>
    </Show>
  );
  function At(props: { row: HistoryEntry }) {
    const ask = () => props.row.ask;
    const task = () =>
      tasks().find(
        (t) => t.id === ask()?.task && t.decision?.revision === ask()?.revision,
      );
    const pending = () => {
      const t = task();
      return t && waiting(t) ? t : undefined;
    };
    return (
      <Show
        when={pending()}
        fallback={
          <p class="truncate py-1 text-koma-dim">
            {ask()?.question} ·{" "}
            {task()?.decision?.answer ?? ask()?.answer ?? "Replaced"}
          </p>
        }
      >
        {card}
      </Show>
    );
  }
  function Earlier() {
    return (
      <For each={missing()} keyed={(t) => t.id}>
        {card}
      </For>
    );
  }
  return { Jump, At, Earlier };
}
