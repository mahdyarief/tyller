import { cn } from "@/core/utils";
import { Disclosure } from "@/ui/disclosure";
import { Icon } from "@/ui/icon";
import { Tick02Icon } from "@hugeicons/core-free-icons";
import { type Element, For, Show } from "solid-js";
import { ClampedText } from "./ClampedText";
import { reminderTime } from "./coordinator-chat/Reminders";
import type { TaskItem, TaskPhase, TaskPlan, TaskSummary } from "./workerSessionModel";

const NAMES: Record<TaskPhase["name"], string> = {
  plan: "Plan",
  execute: "Execute",
  review: "Review",
  test: "Test",
};
const count = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
const stateOf = (phase: TaskPhase) => {
  if (phase.done) return "done";
  return phase.now ? "current" : "to come";
};

const POLICY = {
  must_pass: "Tests must pass",
  investigation: "Investigation",
  not_applicable: "Tests do not apply",
};
const OUTCOME = {
  passed: "Passed",
  failed: "Failed",
  untested: "Untested",
  not_applicable: "Not applicable",
};

export function TaskPhases(props: { task: TaskItem }) {
  return (
    <Show when={props.task.phases?.length}>
      <ol data-task-phases aria-label="Progress" class="@container flex min-w-0 items-center gap-1 overflow-hidden text-[11px]/4 whitespace-nowrap text-koma-dim">
        <For each={props.task.phases} keyed={(phase) => phase.name}>
          {(phase, index) => (
            <li aria-current={phase().now ? "step" : undefined} class="flex shrink-0 items-center gap-1">
              <Show when={index() > 0}><span aria-hidden="true" class="w-2 border-t border-koma-border @max-[18rem]:hidden" /></Show>
              <span class={cn("flex items-center gap-0.5", phase().now && "rounded bg-primary/10 px-1.5 font-semibold text-primary")}>
                <Show when={phase().done}>
                  <Icon icon={Tick02Icon} size={11} strokeWidth={2.5} class="text-primary" />
                </Show>
                {NAMES[phase().name]}
                <span class="sr-only"> {stateOf(phase())}</span>
              </span>
            </li>
          )}
        </For>
      </ol>
      <Show when={props.task.testPolicy}>
        {(policy) => (
          <p class="min-w-0 text-[11px]/4 text-koma-dim">
            {props.task.combined && "Combined · "}{POLICY[policy()]}
            <Show when={props.task.reviewResult === "failed"}>
              <span class="font-medium text-destructive"> · Review failed</span>
            </Show>
            <Show when={props.task.reviewResult === "unchecked"}> · Review incomplete</Show>
            <Show when={props.task.testOutcome}>
              {(outcome) => (
                <span class={cn(outcome() === "failed" && "font-medium text-destructive")}>
                  {" · "}{OUTCOME[outcome()]}
                  <Show when={props.task.testCounts}>{(counts) => ` (${counts().passed}/${counts().total})`}</Show>
                </span>
              )}
            </Show>
          </p>
        )}
      </Show>
    </Show>
  );
}

/** Nobody has to act on it, so it is one quiet line. */
export function TurnWait(props: { at?: number }) {
  return (
    <Show when={props.at}>
      {(at) => <p data-turn-wait class="min-w-0 text-[11px]/4 text-koma-dim">Waits for the turn limit, goes on {reminderTime(at())}</p>}
    </Show>
  );
}

function Labeled(props: { label: string; children: Element }) {
  return (
    <div class="min-w-0">
      <span class="text-[11px] text-koma-dim">{props.label}</span>
      <div class="min-w-0 text-koma-fg/90 [overflow-wrap:anywhere]">{props.children}</div>
    </div>
  );
}

export function PlanText(props: { plan: TaskPlan; doneMeans?: string }) {
  return (
    <div data-task-plan class="flex min-w-0 flex-col gap-1.5 text-xs">
      <p class="font-medium text-koma-fg [overflow-wrap:anywhere]">{props.plan.goal}</p>
      <ol class="flex min-w-0 flex-col gap-1.5">
        <For each={props.plan.parts}>
          {(part, index) => (
            <li class="grid min-w-0 grid-cols-[1rem_minmax(0,1fr)]">
              <span class="text-koma-dim tabular-nums">{index() + 1}</span>
              <div class="min-w-0 [overflow-wrap:anywhere]">
                <p class="text-koma-fg/90">{part.work}</p>
                <p class="text-[11px]/4 text-koma-dim">{part.worker} · <span class="font-mono">{part.files}</span></p>
              </div>
            </li>
          )}
        </For>
      </ol>
      <Show when={props.doneMeans}>{(text) => <Labeled label="Done means">{text()}</Labeled>}</Show>
      <Labeled label="How it is checked">{props.plan.verify}</Labeled>
    </div>
  );
}

/** The plan of an open task, one line until it is opened. */
export function PlanFold(props: { task: TaskItem; open: boolean }) {
  return (
    <Show when={props.task.plan}>
      {(plan) => (
        <Disclosure open={props.open} summary={`Plan · ${count(plan().parts.length, "part")}`}>
          <div class="pl-5"><PlanText plan={plan()} /></div>
        </Disclosure>
      )}
    </Show>
  );
}

const testLine = (summary: TaskSummary) => {
  if (summary.testOutcome === "not_applicable") return "Not applicable";
  if (summary.testOutcome === "untested") return "Untested";
  const by = summary.testedBy ?? "the Coordinator";
  return summary.total
    ? `${summary.passed} of ${summary.total} passed, run by ${by}`
    : `No test result, checked by ${by}`;
};

/** What a finished task came to. What matters stands open, the rest is one line. */
export function SummaryText(props: { task: TaskItem; summary: TaskSummary; said?: string }) {
  const summary = () => props.summary;
  const failed = () => summary().passed < summary().total;
  return (
    <section aria-label="Summary" class="flex min-w-0 flex-col gap-1.5 pt-1">
      {/* The line above can already say it. */}
      <Show when={summary().done !== props.said}>
        <ClampedText class="text-[13px] leading-5 font-medium text-koma-fg" text={summary().done} />
      </Show>
      <dl class="grid min-w-0 grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 [&>dd]:[overflow-wrap:anywhere] [&>dt]:text-koma-dim">
        <dt>Tests</dt>
        <dd class={failed() ? "font-medium text-destructive" : "text-koma-fg"}>{testLine(summary())}</dd>
        <dt>Not checked</dt>
        <dd class="text-koma-fg">{summary().unchecked}</dd>
      </dl>
      <div class="flex min-w-0 flex-col text-koma-dim">
        <Disclosure summary={`How it was done · ${count(summary().parts.length, "part")}`}>
          <ol class="flex min-w-0 flex-col gap-1.5 pl-5">
            <For each={summary().parts}>
              {(how, index) => (
                <li class="min-w-0 [overflow-wrap:anywhere]">
                  <Show when={props.task.plan?.parts[index()]}>
                    {(part) => <p class="text-[11px]/4">{part().work}</p>}
                  </Show>
                  <p class="text-koma-fg/90">{how}</p>
                </li>
              )}
            </For>
          </ol>
        </Disclosure>
        <Show when={summary().files.length}>
          <Disclosure summary={`${count(summary().files.length, "file")} changed`}>
            <ul class="flex min-w-0 flex-col pl-5 font-mono text-[11px]/4 text-koma-fg/90 [overflow-wrap:anywhere]">
              <For each={summary().files}>{(file) => <li>{file}</li>}</For>
            </ul>
          </Disclosure>
        </Show>
      </div>
    </section>
  );
}
