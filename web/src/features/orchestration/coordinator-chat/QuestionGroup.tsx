import { Button } from "@/ui/button";
import { CopyButton } from "@/ui/copy-button";
import { Input } from "@/ui/input";
import { createUniqueId, For, Show, untrack } from "solid-js";
import { TaskPill } from "../TaskPill";
import { createMinuteClock, formatTaskTime } from "../TaskRowModel";
import type { TaskItem } from "../workerSessionModel";
import { draftContext } from "./draft";
import {
  type QuestionRow,
  questionsLeft,
  remainingLabel,
  rowKey,
} from "./questionRows";
import { createRowAnswer, type GroupProps, groupKey } from "./rowAnswer";

/** One marker for the decision, with its task as a link to the details. */
export function DecisionHead(props: {
  task: TaskItem;
  open?: (task: number) => void;
  asked?: number;
}) {
  const name = () => `#${props.task.id} ${props.task.title}`;
  return (
    <div class="decision-head">
      <TaskPill label="Needs you" />
      <Show when={props.open} fallback={<span>{name()}</span>}>
        <Button
          variant="link"
          size="xs"
          title={props.task.title}
          aria-label={`Open task ${name()}`}
          onClick={() => props.open?.(props.task.id)}
        >
          <span class="truncate">{name()}</span>
        </Button>
      </Show>
      <Show when={props.asked}>{(at) => <AskedTime at={at()} />}</Show>
    </div>
  );
}

function AskedTime(props: { at: number }) {
  const now = createMinuteClock();
  return (
    <time title={`Asked ${new Date(props.at).toLocaleString()}`}>
      {formatTaskTime(props.at, now(), false)}
    </time>
  );
}

export function QuestionGroup(props: GroupProps) {
  const context = draftContext();
  return (
    <Show keyed when={context() + groupKey(props)}>
      {(_key: string) => (
        <section
          tabindex={-1}
          data-owner-question={props.task.id}
          aria-label="Needs you"
          class={`owner-question flex flex-col ${props.inline ? "" : "rounded-xl border border-koma-border bg-card p-3"}`}
        >
          <Show when={!props.inline}>
            <DecisionHead task={props.task} open={props.open} />
          </Show>
          <div class="flex flex-wrap items-baseline justify-between gap-x-2">
            <strong class="text-[0.9375rem]/5">
              {props.task.decision?.question}
            </strong>
            <span
              role="status"
              class="text-xs font-semibold text-(--status-decision) tabular-nums"
            >
              {remainingLabel(props.task)}
            </span>
          </div>
          <Show
            when={
              props.task.note &&
              props.task.note !== props.task.decision?.question
            }
          >
            <p class="text-koma-dim">{props.task.note}</p>
          </Show>
          <For each={questionsLeft(props.task)} keyed={rowKey}>
            {(row) => <Row {...props} row={row()} />}
          </For>
        </section>
      )}
    </Show>
  );
}

const option =
  "h-auto min-h-7 max-w-full justify-start gap-2 whitespace-normal wrap-anywhere py-1 text-left text-[0.8125rem]/4 max-sm:min-h-11 pointer-coarse:min-h-11 aria-pressed:border-koma-accent aria-pressed:bg-koma-active";
function Row(props: GroupProps & { row: QuestionRow }) {
  const row = untrack(() => props.row);
  const state = createRowAnswer(props, row);
  const label = createUniqueId();
  const hint = () => (row.multiple ? "Select one or more" : "Select one");
  return (
    <fieldset
      aria-labelledby={label}
      class="grid min-w-0 grid-cols-1 gap-1.5 border-t border-koma-border pt-2"
    >
      <strong id={label} class="text-sm font-semibold">
        {row.question}
      </strong>
      <Show when={state.earlier()}>
        {(old) => (
          <div class="flex flex-wrap items-center gap-1 text-xs">
            Earlier answer draft from a previous engine
            <CopyButton
              label="Copy draft"
              text={[...old().selected, old().text].filter(Boolean).join(", ")}
            />
            <Button
              variant="ghost"
              class="pointer-coarse:min-h-11"
              onClick={state.discard}
            >
              Discard draft
            </Button>
          </div>
        )}
      </Show>
      <Show
        when={!state.sent()}
        fallback={<span role="status">Answer saved</span>}
      >
        <Show when={row.detail}>
          <p class="text-koma-dim">{row.detail}</p>
        </Show>
        <Show when={row.choices.length}>
          <span class="text-xs text-koma-dim">{hint()}</span>
          <div class="flex min-w-0 flex-wrap gap-1.5">
            <For each={row.choices}>
              {(choice) => {
                const picked = () =>
                  !state.draft().other &&
                  state.draft().selected.includes(choice);
                return (
                  <Button
                    type="button"
                    class={option}
                    variant="outline"
                    aria-pressed={picked() ? "true" : "false"}
                    disabled={state.disabled()}
                    onClick={() => state.toggle(choice)}
                  >
                    <span class="min-w-0">
                      <Show when={picked()}>
                        <span aria-hidden="true">✓ </span>
                      </Show>
                      {choice}
                      <Show when={choice === row.recommended}>
                        <span class="ml-1 text-xs font-semibold text-koma-dim">
                          Recommended
                        </span>
                      </Show>
                    </span>
                  </Button>
                );
              }}
            </For>
            <Show when={row.allowText}>
              <Button
                type="button"
                class={option}
                variant="outline"
                aria-pressed={state.draft().other ? "true" : "false"}
                disabled={state.disabled()}
                onClick={state.other}
              >
                Other
              </Button>
            </Show>
          </div>
        </Show>
        <Show when={row.allowText && state.draft().other}>
          <Input
            aria-label={`Your answer to ${row.question}`}
            placeholder="Write your answer"
            class="min-h-11"
            value={state.draft().text}
            disabled={state.disabled()}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.preventDefault();
            }}
            onInput={(e) => state.write(e.currentTarget.value)}
          />
        </Show>
        <Show when={state.tooLong()}>
          <span role="alert">Shorten your answer to 2048 bytes.</span>
        </Show>
        <Button
          type="button"
          class="justify-self-start max-sm:min-h-11 pointer-coarse:min-h-11"
          disabled={state.disabled() || !state.ready()}
          aria-label={`Send answer to ${row.question}`}
          onClick={() => void state.send()}
        >
          {state.busy() ? "Sending…" : "Send answer"}
        </Button>
        <Show when={state.error()}>
          <p role="alert">{state.error()}</p>
        </Show>
      </Show>
    </fieldset>
  );
}
