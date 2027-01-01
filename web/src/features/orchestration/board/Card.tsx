import { cn } from "@/core/utils";
import { AgentGlyph } from "@/features/tabs";
import { Button } from "@/ui/button";
import { createMemo, createUniqueId, Show } from "solid-js";
import { agentName } from "../AgentSelect";
import { remainingLabel } from "../coordinator-chat/questionRows";
import { TaskEvidence } from "../TaskEvidence";
import { TaskSteps, TurnWait } from "../TaskFlow";
import { TaskLinks } from "../TaskLinks";
import { formatTaskTime } from "../TaskRowModel";
import { noteOf } from "../waitingLabel";
import { type BoardCard, cardLabel, formatElapsed } from "./boardState";

/** What a card has room for; the task has the rest. */
const firstSentence = (text?: string) =>
  text && (/^.+?[.!?](?=\s+\p{Lu})/su.exec(text)?.[0] ?? text);

export default function Card(props: {
  card: BoardCard;
  attention: boolean;
  showSpace: boolean;
  opening: boolean;
  outdated?: boolean;
  now: number;
  minute: number;
  open: (card: BoardCard) => void;
}) {
  const task = () => props.card.task;
  const run = () => (task().run?.active ? task().run : undefined);
  const quiet = () =>
    task().attention === "quiet" ? run()?.quietSince : undefined;
  const label = () => cardLabel(task());
  const currentStep = createMemo(() => {
    const phase = task().phases?.find((step) => step.now);
    return phase && [phase];
  });
  const other = () => !run() && !!task().activeRuns;
  const routineWork = () =>
    task().status === "in_progress" &&
    !task().attention &&
    (run() || other() || currentStep());
  const question = () => {
    const decision = task().decision;
    if (!props.attention || decision?.answer || decision?.closed) return;
    return decision?.question;
  };
  /** A failure or a missing prompt is work to continue, not a decision. */
  const decides = () =>
    !!question() ||
    !!remainingLabel(task()) ||
    !["failed", "brief"].includes(task().attention ?? "");
  const context = createMemo(() => {
    if (!props.attention) return;
    const known = [task().title, question(), run()?.progress];
    return firstSentence(
      [task().plan?.goal, noteOf(task()), task().doneMeans].find(
        (line) => line && !known.includes(line),
      ),
    );
  });
  const note = () =>
    !props.attention && task().note !== run()?.progress && noteOf(task());
  const about = createUniqueId();
  const time = () => {
    if (props.opening) return "Opening…";
    const since = quiet() ?? run()?.startedAt;
    return since !== undefined
      ? `for ${formatElapsed(since, props.now)}`
      : formatTaskTime(
          task().updatedAt ?? task().createdAt,
          props.minute,
          false,
        );
  };
  const branch = () => task().checkout?.branch || task().branch;
  const worktree = () => {
    const checkout = task().checkout;
    if (!checkout?.branch) return;
    const receipt = checkout.history?.at(-1);
    const part =
      checkout.task !== task().id ? ` for task #${checkout.task}` : "";
    if (receipt?.removed) return `Worktree removed${part}`;
    if (receipt) return `Worktree retained${part}`;
    return `Worktree${part}`;
  };
  return (
    <li
      data-board-card={props.card.key}
      class={cn(
        props.attention && "border-l-4 border-l-(--board-decision)",
        task().attention === "failed" && "border-l-4 border-l-destructive",
        props.card.nested && "ml-4",
      )}
    >
      <Button
        variant="ghost"
        data-board-open=""
        aria-label={
          question() ? `Review decision for ${task().title}` : task().title
        }
        aria-describedby={props.attention ? `${about}-request ${about}` : about}
        aria-busy={props.opening ? "true" : undefined}
        onClick={() => props.open(props.card)}
      >
        <span class="board-title">{task().title}</span>
        <Show when={props.attention}>
          <span id={`${about}-request`} class="board-request">
            <span
              class={
                task().attention === "failed"
                  ? "font-bold text-(--status-failure)"
                  : "font-bold text-(--board-decision)"
              }
            >
              {remainingLabel(task()) ?? label()[0]}
            </span>
            <Show when={question() && question() !== task().title}>
              <span class="board-title">{question()}</span>
            </Show>
            <Show when={context()}>
              <span class="board-context">{context()}</span>
            </Show>
            <span class="board-review">
              {decides() ? "Review decision" : "Open task"}
            </span>
          </span>
        </Show>
      </Button>
      <div id={about} class="board-details text-xs text-koma-dim">
        <div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
          <TaskSteps phases={currentStep()} />
          {other() && "Still running"}
          <Show
            when={
              !props.attention && !routineWork() && task().status !== "done"
            }
          >
            <span
              data-tone={task().attention}
              class={cn(
                "rounded border border-transparent px-1.5 font-medium",
                label()[1],
              )}
            >
              {label()[0]}
            </span>
          </Show>
          <Show when={task().agent}>
            {(agent) => (
              <p class="flex min-w-0 items-center gap-1.5">
                <AgentGlyph
                  agent={agent().provider}
                  size={12}
                  class="shrink-0"
                />
                <span class="min-w-0">
                  {[
                    other() && "Last run",
                    agent().name,
                    agentName(agent().provider),
                    agent().account,
                    agent().model,
                    agent().role,
                    agent().coordinator && "for the Coordinator",
                    quiet() &&
                      `running ${formatElapsed(run()?.startedAt ?? 0, props.now)}`,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              </p>
            )}
          </Show>
          <Show when={props.showSpace}>
            <span>{props.card.space.name}</span>
          </Show>
          <span class="ml-auto tabular-nums">{time()}</span>
        </div>
        <TaskEvidence
          task={task()}
          space={props.card.space.key}
          outdated={props.outdated}
        />
        <TurnWait at={task().turnAt} />
        <Show when={run()?.progress && run()?.progress !== question()}>
          <p class={cn("text-koma-fg", !props.attention && "line-clamp-2")}>
            {run()?.progress}{" "}
            <span class="text-koma-dim">
              {formatTaskTime(run()?.reportedAt, props.minute, false)}
            </span>
          </p>
        </Show>
        <Show when={note()}>
          {(text) => (
            <p
              class={
                task().attention === "failed"
                  ? "text-destructive"
                  : "line-clamp-2"
              }
            >
              {text()}
            </p>
          )}
        </Show>
        <Show when={!props.card.nested && props.card.parent}>
          <p>Part of {props.card.parent}</p>
        </Show>
        <Show when={props.card.parts}>
          {(parts) => (
            <span class="tabular-nums">
              {parts().done}/{parts().total} done
            </span>
          )}
        </Show>
        <Show when={branch()}>
          <p class="border-t border-koma-border pt-1">
            {worktree()} <code class="font-mono">{branch()}</code>
          </p>
        </Show>
        <Show when={props.card.space.window}>
          <span>other window</span>
        </Show>
        <TaskLinks short task={task()} folder={props.card.space.folder} />
      </div>
    </li>
  );
}
