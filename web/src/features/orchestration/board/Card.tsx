import { cn } from "@/core/utils";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { createMemo, createUniqueId, Show } from "solid-js";
import { agentName } from "../AgentSelect";
import { TurnWait } from "../TaskFlow";
import { TONES } from "../TaskLines";
import { TaskLinks } from "../TaskLinks";
import { formatTaskTime } from "../TaskRowModel";
import { noteOf } from "../waitingLabel";
import { type BoardCard, cardLabel, formatElapsed } from "./boardState";
import { cardEvidence } from "./cardEvidence";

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
  const running = () =>
    task().status === "in_progress" && !task().attention && run();
  const phase = () => task().phases?.find((item) => item.now)?.name;
  const evidence = createMemo(() => cardEvidence(task()));
  const question = () => {
    const decision = task().decision;
    if (!props.attention || decision?.answer || decision?.closed) return;
    return decision?.question;
  };
  const context = createMemo(() => {
    if (!props.attention) return [];
    const lines = [task().plan?.goal, noteOf(task()), task().doneMeans];
    return [...new Set(lines)].filter(
      (line) =>
        line &&
        line !== task().title &&
        line !== question() &&
        line !== run()?.progress,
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
        "relative grid min-w-0 grid-cols-1 gap-1.5 rounded-lg border border-koma-border bg-card px-3 py-2.5 text-card-foreground hover:border-ring has-focus-visible:ring-2 has-focus-visible:ring-ring",
        props.attention && "border-l-4 border-l-(--board-decision)",
        task().attention === "failed" && "border-l-4 border-l-destructive",
        props.card.nested && "ml-4",
      )}
    >
      <Button
        variant="ghost"
        data-board-open=""
        class="static grid h-auto min-w-0 grid-cols-1 justify-items-start gap-1.5 rounded-none border-0 p-0 text-left whitespace-normal hover:bg-transparent focus-visible:ring-0 active:not-aria-[haspopup]:translate-none dark:hover:bg-transparent"
        aria-label={
          question() ? `Review options for ${task().title}` : task().title
        }
        aria-describedby={props.attention ? `${about}-request ${about}` : about}
        aria-busy={props.opening ? "true" : undefined}
        onClick={() => props.open(props.card)}
      >
        <span class="min-w-0 text-[0.9375rem]/5 font-semibold">
          {task().title}
        </span>
        <Show when={props.attention}>
          <span
            id={`${about}-request`}
            class="grid min-w-0 grid-cols-1 gap-1.5"
          >
            <span class="font-bold text-(--board-decision)">{label()[0]}</span>
            <Show when={question() && question() !== task().title}>
              <span class="text-[0.9375rem]/5 font-semibold">{question()}</span>
            </Show>
            <Show when={context().length}>
              <span class="text-[0.8125rem]/5 font-normal text-koma-fg/85">
                {context().join(" · ")}
              </span>
            </Show>
            <span class="justify-self-start rounded-md bg-(--board-decision) px-2.5 py-1.5 font-bold text-koma-bg">
              {question() ? "Review options" : "Review request"}
            </span>
          </span>
        </Show>
      </Button>
      <div
        id={about}
        class="grid min-w-0 grid-cols-1 gap-1.5 text-xs text-koma-dim"
      >
        <div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
          <Show when={phase()}>
            {(name) => (
              <span aria-current="step" class="font-bold text-(--board-phase)">
                {name()[0].toUpperCase() + name().slice(1)}
              </span>
            )}
          </Show>
          <Show
            when={!props.attention && !running() && task().status !== "done"}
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
        <Show when={evidence()}>
          {(result) => (
            <div data-board-evidence="">
              <Show when={result().required}>
                <p>{result().required}</p>
              </Show>
              <p
                class={cn(
                  "font-semibold",
                  result().failed && TONES.failed,
                  result().passed && !props.outdated && "text-(--board-pass)",
                )}
              >
                {props.outdated && "Last known result · "}
                {result().text}
              </p>
            </div>
          )}
        </Show>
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
                task().attention === "failed" ? TONES.failed : "line-clamp-2"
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
