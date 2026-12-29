import { Button } from "@/ui/button";
import { Textarea } from "@/ui/textarea";
import { createMemo, createSignal, For, Show } from "solid-js";
import type { TaskItem } from "../workerSessionModel";
import { chatRequest } from "./chatRequest";
import type { HistoryEntry } from "./history";

type Scope = Parameters<typeof chatRequest>[0];
export const waiting = (t: TaskItem) =>
  t.status === "needs_you" && !!t.decision && !t.decision.answer;

export function OwnerQuestion(props: {
  task: TaskItem;
  scope: Scope;
  disabled?: boolean;
  inline?: boolean;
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
}) {
  const [text, edit] = createSignal("");
  const [field, open] = createSignal<"" | "changes" | "other">("");
  let choices: HTMLDivElement | undefined;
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
  async function send(value: string, close = false) {
    if (pending || disabled() || !value.trim()) return;
    if (new TextEncoder().encode(value).length > 2048) {
      fail("Shorten your answer to 2,048 bytes or less.");
      return;
    }
    pending = true;
    sending(true);
    fail("");
    try {
      const result = await chatRequest(props.scope, {
        kind: "answerTask",
        task: props.task.id,
        revision: props.task.revision,
        text: close ? "" : value.trim(),
        close,
      });
      if (result.kind !== (close ? "changed" : "accepted")) throw Error();
      accepted(value);
    } catch (e) {
      pending = false;
      sending(false);
      fail(
        /changed|already answered|stale_context/.test(String(e))
          ? "Question changed or already answered. Check Tasks."
          : "Check Tasks and try again.",
      );
    }
  }
  return (
    <Show
      when={!sent()}
      fallback={<p class="truncate text-koma-dim">You · {sent()}</p>}
    >
      <section
        data-owner-question={props.task.id}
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
        <strong class="text-sm">{decision()?.question}</strong>
        <Show when={!typing()}>
          <div ref={choices} class="flex flex-wrap gap-2 empty:hidden">
            <For each={ordered()}>
              {(choice) => (
                <Button
                  class="h-auto min-h-7 max-w-full flex-wrap whitespace-normal py-1 max-sm:min-h-11"
                  disabled={disabled()}
                  variant={
                    choice === best() ? "default" : "outline"
                  }
                  onClick={() =>
                    decision()?.confirm && !closes(choice)
                      ? open("changes")
                      : void send(choice, closes(choice))
                  }
                >
                  {choice}
                  <Show when={choice === best()}>
                    <span class="text-[11px] opacity-80">Recommended</span>
                  </Show>
                </Button>
              )}
            </For>
            <Button
              class="h-auto min-h-7 max-sm:min-h-11"
              disabled={disabled()}
              variant="outline"
              onClick={() => open("other")}
            >
              Other
            </Button>
          </div>
        </Show>
        <Show when={typing()}>
          <div class="flex min-w-0 items-end gap-2">
            <Textarea
              ref={(el) => {
                if (field()) queueMicrotask(() => el.focus());
              }}
              rows={1}
              class="max-h-36 min-h-7 min-w-0 flex-1 py-1 max-sm:min-h-11"
              aria-label={field() === "changes" ? "Requested changes" : "Your answer"}
              placeholder={
                field() === "changes" ? "What should change?" : "Write your answer"
              }
              value={text()}
              disabled={disabled()}
              onInput={(e) => edit(e.currentTarget.value)}
            />
            <Button
              class="max-sm:min-h-11"
              variant="secondary"
              disabled={disabled() || !text().trim()}
              onClick={() => void send(text())}
            >
              Send
            </Button>
          </div>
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
  tasks: () => TaskItem[],
  rows: () => HistoryEntry[],
  log: () => HTMLElement | undefined,
  disabled: () => boolean,
) {
  const open = createMemo(() => tasks().filter(waiting));
  const missing = createMemo(() => {
    const seen = new Set(
      rows().map((r) => r.ask && `${r.ask.task}/${r.ask.revision}`),
    );
    return open().filter((t) => !seen.has(`${t.id}/${t.decision?.revision}`));
  });
  let next = 0;
  function Jump() {
    return (
      <Show when={open().length}>
        <Button
          variant="ghost"
          class="text-amber-800 dark:text-amber-300 max-sm:min-h-11"
          onClick={() => {
            const cards = log()?.querySelectorAll<HTMLElement>(
              "[data-owner-question]",
            );
            if (cards?.length) {
              const card = cards[next++ % cards.length];
              card.scrollIntoView({ block: "center" });
              card
                .querySelector<HTMLElement>("button,textarea")
                ?.focus({ preventScroll: true });
            }
          }}
        >
          Needs you · {open().length}
        </Button>
      </Show>
    );
  }
  const card = (task: () => TaskItem) => (
    <OwnerQuestion scope={scope} task={task()} disabled={disabled()} />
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
