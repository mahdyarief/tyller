import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { OptionList } from "@/ui/option-list";
import {
  createMemo,
  createSignal,
  For,
  Loading,
  lazy,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import type { RulesPlace } from "../rules";
import { PlanText } from "../TaskFlow";
import type { WorkerSession } from "../WorkerPanel";
import type { TaskItem } from "../workerSessionModel";
import { AnswerDrafts } from "./AnswerDrafts";
import { chatRequest } from "./chatRequest";
import type { HistoryEntry } from "./history";
import { QuestionGroup } from "./QuestionGroup";
import { questionsLeft, remainingLabel } from "./questionRows";
import type { TaskMessage } from "./TaskComposer";
import { delivery } from "./taskDelivery";

const TaskComposer = lazy(() => import("./TaskComposer"));
const SELECT_PLAN = "Use the plan buttons to approve or request changes.";
const GONE = "Question changed or already answered. Check Tasks.";
const gone = (e: unknown) =>
  /changed|already answered|stale_context/.test(String(e)) ? GONE : undefined;

type Scope = Parameters<typeof chatRequest>[0];
export const waiting = (t: TaskItem) =>
  t.status === "needs_you" && !!t.decision && !t.decision.answer;

/** Focuses the question, not a choice: a held Enter must not answer it. */
export function showQuestion(question?: HTMLElement | null) {
  question?.scrollIntoView?.({ block: "nearest" });
  question?.focus({ preventScroll: true });
}

function target(scope: Scope, task: TaskItem) {
  return JSON.stringify([
    scope.spaceId,
    scope.activationEpoch,
    task.id,
    task.createdAt,
    task.revision,
    task.decision,
    task.plan,
  ]);
}

export function OwnerQuestion(props: {
  task: TaskItem;
  scope: Scope;
  disabled?: boolean;
  inline?: boolean;
  place?: RulesPlace;
}) {
  return (
    <Show when={waiting(props.task)}>
      <Show
        when={props.task.decision?.questions}
        fallback={
          <Show keyed when={target(props.scope, props.task)}>
            {(_target: string) => <Answer {...props} />}
          </Show>
        }
      >
        <QuestionGroup {...props} />
      </Show>
    </Show>
  );
}

// Older task snapshots did not distinguish an unrelated replacement question.
export function approvalPlan(task: TaskItem) {
  if (task.decision?.planApproval !== false && task.plan?.approved === false)
    return task.plan;
}

function DecisionContext(props: { task: TaskItem }) {
  const plan = () => approvalPlan(props.task);
  const question = () => props.task.decision?.question;
  const note = () => props.task.note?.trim();
  const goal = () => plan()?.goal.trim();
  return (
    <>
      <Show when={plan()}>
        <span class="text-xs font-semibold text-amber-800 dark:text-amber-300">
          {props.task.decision?.planApproval ? "Plan approval" : "Plan"}
        </span>
      </Show>
      <strong class="text-[0.9375rem]/5 font-semibold">{question()}</strong>
      <Show when={goal() && goal() !== question()}>
        <p class="text-koma-fg/90">{goal()}</p>
      </Show>
      <Show when={note() && note() !== question() && note() !== goal()}>
        <p class="whitespace-pre-wrap text-koma-dim">{note()}</p>
      </Show>
      <Show when={plan()}>
        {(value) => (
          <Disclosure
            summary="View plan and checks"
            summaryClass="font-semibold text-primary"
          >
            <div class="pl-5">
              <PlanText
                plan={value()}
                doneMeans={props.task.doneMeans}
                hideGoal
              />
            </div>
          </Disclosure>
        )}
      </Show>
    </>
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
  const { scope, task, revision, about, identity } = untrack(() => ({
    scope: { ...props.scope },
    task: props.task.id,
    revision: props.task.revision,
    about: `answer/${props.task.id}/${props.task.decision?.revision}`,
    identity: target(props.scope, props.task),
  }));
  const transaction = delivery(scope, about);
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  const current = () =>
    alive &&
    transaction.current() &&
    waiting(props.task) &&
    identity === target(props.scope, props.task);
  const busy = transaction.busy;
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
  const options = () => [
    ...ordered().map((label) => ({ label, recommended: label === best() })),
    { label: "Other" },
  ];
  // Read from the host's own order, before the recommended choice moves first.
  const closes = (choice: string) => {
    const d = decision();
    if (d?.confirm) return choice === d.choices[0];
    return !!d?.next && choice === d.choices.at(-1);
  };
  // Only the explicit choice carries the pending plan question's revision.
  const plan = () =>
    decision()?.planApproval === true && !!approvalPlan(props.task);
  const typing = () => !!field() || !ordered().length;
  const disabled = () => props.disabled || busy();

  async function answer(text: string, close: boolean, message?: TaskMessage) {
    if (!current() || props.disabled) throw Error("stale_context");
    if (message && plan() && text === decision()?.choices[0])
      throw Error(SELECT_PLAN);
    const result = await chatRequest(scope, {
      kind: "answerTask",
      task,
      revision,
      text: close ? "" : text,
      close,
      ...(!message && plan() && text === decision()?.choices[0]
        ? { approvePlanRevision: decision()?.revision }
        : {}),
      ...(message?.images
        ? { images: message.images, choiceRevision: message.choiceRevision }
        : {}),
    });
    // The host also settles some choices alone, without a turn.
    if (
      result.kind !== "changed" &&
      (close || result.kind !== "accepted" || result.request !== about)
    )
      throw Error();
    if (!current()) return;
    // In the task list the next open question follows, else the first one.
    const asked = [
      ...(section
        ?.closest('[role="list"]')
        ?.querySelectorAll<HTMLElement>("[data-owner-question]") ?? []),
    ];
    const next = section && (asked[asked.indexOf(section) + 1] ?? asked[0]);
    accepted(text);
    if (next !== section) showQuestion(next);
  }
  function pick(index: number) {
    if (!current() || disabled() || transaction.locked() || typing()) return;
    const choice = ordered()[index];
    if (choice === undefined) open("other");
    else if (
      (decision()?.confirm && !closes(choice)) ||
      (plan() && choice === decision()?.choices[1])
    )
      open("changes");
    else void send(choice, closes(choice));
  }
  async function send(value: string, close = false) {
    if (disabled() || !current() || !transaction.begin()) return;
    const selected = document.activeElement;
    fail("");
    try {
      await answer(value, close);
    } catch (e) {
      if (!current()) return;
      fail(gone(e) ?? "Check Tasks and try again.");
      queueMicrotask(() => {
        if (!current()) return;
        if (selected instanceof HTMLElement && choices?.contains(selected))
          selected.focus();
        else showQuestion(section);
      });
    } finally {
      transaction.end();
    }
  }
  return (
    <Show
      when={!sent()}
      fallback={
        <p role="status" class="wrap-anywhere text-koma-dim">
          You · {sent()}
        </p>
      }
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
            <span class="min-w-0 wrap-anywhere text-koma-dim">
              #{props.task.id} · {props.task.title}
            </span>
          </div>
        </Show>
        <DecisionContext task={props.task} />
        <Show when={!typing()}>
          <OptionList
            ref={(list) => {
              choices = list;
            }}
            label="Answers"
            options={options()}
            disabled={disabled()}
            onPick={pick}
          />
        </Show>
        <Show when={typing()}>
          <Loading>
            <TaskComposer
              scope={scope}
              about={about}
              createdAt={props.task.createdAt}
              label={
                field() === "changes" ? "Requested changes" : "Your answer"
              }
              placeholder={
                field() === "changes"
                  ? "What should change?"
                  : "Write your answer"
              }
              place={props.place}
              limit={2048}
              disabled={props.disabled}
              focus={!!field()}
              refused={(e) =>
                e instanceof Error && e.message === SELECT_PLAN
                  ? SELECT_PLAN
                  : gone(e)
              }
              send={(message) => answer(message.text, false, message)}
            />
          </Loading>
          <Show when={field()}>
            <Button
              class="self-start max-sm:min-h-11"
              variant="ghost"
              disabled={disabled()}
              onClick={() => {
                if (disabled() || transaction.locked()) return;
                open("");
                queueMicrotask(() => choices?.querySelector("button")?.focus());
              }}
            >
              Back
            </Button>
          </Show>
        </Show>
        <Show when={busy()}>
          <p role="status" class="text-xs text-koma-dim">
            Sending answer…
          </p>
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
  belongs: (task: number) => boolean = () => true,
) {
  const tasks = (): TaskItem[] =>
    (session()?.catalog?.()?.tasks ?? []).filter((t) => belongs(t.id));
  const open = createMemo(() => tasks().filter(waiting));
  const missing = createMemo(() => {
    const seen = new Set(
      rows().map((r) => r.ask && `${r.ask.task}/${r.ask.revision}`),
    );
    return open().filter((t) => !seen.has(`${t.id}/${t.decision?.revision}`));
  });
  // The longest wait first, as in the Needs you column of the Board.
  const oldest = createMemo(() =>
    [...open()].sort(
      (a, b) =>
        (a.updatedAt ?? a.createdAt ?? 0) - (b.updatedAt ?? b.createdAt ?? 0) ||
        a.id - b.id,
    ),
  );
  const show = (task: TaskItem) => {
    const openTask = session()?.props?.openChatTask;
    if (openTask) openTask(task.id);
    else
      showQuestion(log()?.querySelector(`[data-owner-question="${task.id}"]`));
  };
  function Jump() {
    const label = () =>
      `Needs you · ${open().reduce((n, t) => n + (questionsLeft(t).length || 1), 0)}`;
    const tone = "text-amber-800 dark:text-amber-300 max-sm:min-h-11";
    return (
      <Show when={open().length}>
        <Show
          when={open().length > 1}
          fallback={
            <Button
              variant="ghost"
              class={tone}
              onClick={() => show(open()[0])}
            >
              {label()}
            </Button>
          }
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
                  <MenuItem
                    class="pointer-coarse:min-h-11"
                    title={task().title}
                    onSelect={() => show(task())}
                  >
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
    <Show
      when={session()?.props?.openChatTask}
      fallback={
        <OwnerQuestion scope={scope} task={task()} disabled={disabled()} />
      }
    >
      <div
        data-owner-question={task().id}
        role="group"
        aria-label="Needs you"
        class="owner-question grid grid-cols-[minmax(0,1fr)_auto] items-center border-l-2 border-amber-500 pl-2"
      >
        <strong class="col-span-full text-xs text-amber-800 dark:text-amber-300">
          {remainingLabel(task()) ?? "Needs you"}
        </strong>
        <div class="min-w-0">
          <strong>{task().decision?.question}</strong>
          <Show when={approvalPlan(task())?.goal}>
            {(goal) => <p class="text-koma-dim">{goal()}</p>}
          </Show>
        </div>
        <Button
          size="xs"
          variant="outline"
          class="max-sm:min-h-11"
          aria-label={`Open ${task().title}`}
          onClick={() => session()?.props.openChatTask?.(task().id)}
        >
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
          <p class="wrap-anywhere py-1 text-koma-dim">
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
      <>
        <For each={tasks()} keyed={(t) => t.id}>
          {(task) => <AnswerDrafts scope={scope} task={task()} />}
        </For>
        <For each={missing()} keyed={(t) => t.id}>
          {card}
        </For>
      </>
    );
  }
  return { Jump, At, Earlier };
}
