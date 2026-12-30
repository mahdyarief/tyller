import { cn } from "@/core/utils";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { ScrollArea } from "@/ui/scroll-area";
import { createEffect, createSignal, createUniqueId, For, Show, untrack } from "solid-js";
import { agentName } from "../AgentSelect";
import { TaskPhases, TurnWait } from "../TaskFlow";
import { TONES } from "../TaskLines";
import { TaskLinks } from "../TaskLinks";
import { formatTaskTime } from "../TaskRowModel";
import { noteOf } from "../waitingLabel";
import type { OlderCards } from "./boardOlder";
import {
  type BoardCard,
  type COLUMNS,
  cardLabel,
  formatElapsed,
  type ListView,
} from "./boardState";

const PAGE = 50;

function Card(props: {
  card: BoardCard;
  attention: boolean;
  showSpace: boolean;
  opening: boolean;
  /** To the second, for what runs. */
  now: number;
  /** To the minute, for ages. */
  minute: number;
  open: (card: BoardCard) => void;
}) {
  const task = () => props.card.task;
  const run = () => (task().run?.active ? task().run : undefined);
  const quiet = () => (task().attention === "quiet" ? run()?.quietSince : undefined);
  const label = () => cardLabel(task());
  const note = () => (task().note === run()?.progress ? undefined : noteOf(task()));
  const about = createUniqueId();
  const time = () => {
    if (props.opening) return "Opening…";
    const since = quiet() ?? run()?.startedAt;
    return since !== undefined
      ? `for ${formatElapsed(since, props.now)}`
      : formatTaskTime(task().updatedAt ?? task().createdAt, props.minute, false);
  };
  return (
    <li
      data-board-card={props.card.key}
      class={cn(
        "relative grid min-w-0 gap-1 rounded-md border bg-koma-bg px-2.5 py-2 hover:bg-koma-hover has-focus-visible:border-ring has-focus-visible:ring-3 has-focus-visible:ring-ring/30",
        props.attention ? "border-amber-500/50" : "border-koma-border",
        task().attention === "failed" && "border-red-700 dark:border-red-500",
        task().status === "waiting" && !props.attention && "border-dashed",
        props.card.nested && "ml-4",
      )}
    >
      {/* The whole card is the target; its name is only the title. */}
      <button
        type="button"
        class="line-clamp-2 min-w-0 text-left text-xs font-medium break-words text-koma-fg outline-none after:absolute after:inset-0"
        aria-describedby={about}
        title={note()}
        aria-busy={props.opening ? "true" : undefined}
        onClick={() => props.open(props.card)}
      >
        {task().title}
      </button>
      <div id={about} class="grid min-w-0 gap-1 text-[11px] text-koma-dim">
        <Show when={!props.card.nested && props.card.parent}>
          <p class="truncate">Part of {props.card.parent}</p>
        </Show>
        <TaskPhases phases={task().phases} />
        <TurnWait at={task().turnAt} />
        <Show when={run()?.progress}>
          <p class="line-clamp-2 break-words text-koma-fg">
            {run()?.progress}{" "}
            <span class="text-koma-dim">
              {formatTaskTime(run()?.reportedAt, props.minute, false)}
            </span>
          </p>
        </Show>
        <Show when={task().agent}>
          {(agent) => (
            <p class="flex min-w-0 items-center gap-1.5">
              <AgentGlyph agent={agent().provider} size={12} class="shrink-0" />
              <span class="line-clamp-2 min-w-0 break-words">
                {[
                  agent().name,
                  agentName(agent().provider),
                  agent().account,
                  agent().model,
                  agent().role,
                  agent().coordinator && "for the Coordinator",
                  quiet() && `running ${formatElapsed(run()?.startedAt ?? 0, props.now)}`,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
            </p>
          )}
        </Show>
        <Show when={note()}>
          {(text) => (
            <p class={cn("truncate text-xs", task().attention ? TONES[task().attention === "failed" ? "failed" : "plain"] : "")}>
              {text()}
            </p>
          )}
        </Show>
        <Show when={task().branch || props.card.space.window}>
          <p class="flex min-w-0 flex-wrap items-center gap-1.5">
            <Show when={task().branch}>
              <span class="max-w-full truncate rounded border border-koma-border px-1 font-mono">
                {task().branch}
              </span>
            </Show>
            <Show when={props.card.space.window}>
              <span class="rounded border border-koma-border px-1">other window</span>
            </Show>
          </p>
        </Show>
        <TaskLinks short task={task()} folder={props.card.space.folder} />
        <div class="flex min-w-0 items-center gap-1.5">
          <span
            data-tone={task().attention}
            class={cn(
              "rounded-full border border-transparent px-2 font-medium whitespace-nowrap",
              label()[1],
            )}
          >
            {label()[0]}
          </span>
          <Show when={props.card.parts}>
            {(parts) => (
              <span class="shrink-0 tabular-nums">
                {parts().done}/{parts().total} done
              </span>
            )}
          </Show>
          <Show when={props.showSpace}>
            <span class="min-w-0 truncate">{props.card.space.name}</span>
          </Show>
          <span class="ml-auto shrink-0 tabular-nums">{time()}</span>
        </div>
      </div>
    </li>
  );
}

export default function BoardColumn(props: {
  column: (typeof COLUMNS)[number];
  cards: readonly BoardCard[];
  /** There are more that were not read yet. */
  older?: OlderCards;
  /** The one a phone shows. */
  current: boolean;
  showSpace: boolean;
  opening?: string;
  now: number;
  minute: number;
  /** How far the person had come; kept up to date here. */
  view: ListView;
  /** Every Space was read once, so the place in the list can be found again. */
  ready: boolean;
  open: (card: BoardCard) => void;
}) {
  const view = untrack(() => props.view);
  const [limit, setLimit] = createSignal(view.limit || PAGE);
  let list!: HTMLDivElement;
  let top = view.top;
  createEffect(
    () => props.ready,
    (ready) => {
      if (!ready || !top) return;
      list.scrollTop = top;
      top = 0;
    },
  );
  const attention = () => props.column.id === "needs_you";
  const showMore = () => {
    view.limit = limit() + PAGE;
    setLimit(view.limit);
  };
  return (
    <section
      aria-label={props.column.label}
      data-column={props.column.id}
      class={cn(
        "flex min-h-0 min-w-0 flex-col gap-2 rounded-md p-2",
        attention() ? "bg-amber-500/10" : "bg-koma-panel",
        !props.current && "max-md:hidden",
      )}
    >
      {/* On a phone the switcher above says the same. */}
      <h3
        class={cn(
          "flex items-center gap-2 px-0.5 text-[11px] font-semibold max-md:sr-only",
          attention() ? "text-koma-fg" : "text-koma-dim",
        )}
      >
        <span>{props.column.label}</span>
        <span class="font-normal tabular-nums">
          {props.cards.length}
          {props.older ? "+" : ""}
        </span>
      </h3>
      <ScrollArea
        class="min-h-0 flex-1"
        viewportProps={{
          ref: (element) => {
            list = element;
          },
          onScroll: () => {
            view.top = list.scrollTop;
          },
        }}
      >
        <Show
          when={props.cards.length}
          fallback={<p class="px-0.5 py-1 text-[11px] text-koma-dim">{props.column.empty}</p>}
        >
          <ul class="grid gap-1.5 p-0.5">
            <For each={props.cards.slice(0, limit())} keyed={(card) => card.key}>
              {(card) => (
                <Card
                  card={card()}
                  attention={attention()}
                  showSpace={props.showSpace}
                  opening={props.opening === card().key}
                  now={props.now}
                  minute={props.minute}
                  open={props.open}
                />
              )}
            </For>
          </ul>
          <Show when={props.cards.length > limit()}>
            <Button size="sm" variant="ghost" onClick={showMore}>
              Show {Math.min(PAGE, props.cards.length - limit())} more
            </Button>
          </Show>
        </Show>
        <Show when={props.cards.length <= limit() && props.older}>
          {(older) => (
            <>
              <Show when={older().error}>
                <p role="alert" class="px-0.5 py-1 text-[11px] break-words text-destructive">
                  {older().error}
                </p>
              </Show>
              <Button
                size="sm"
                variant="ghost"
                disabled={older().loading}
                onClick={() => {
                  showMore();
                  older().load();
                }}
              >
                {older().error ? "Try again" : "Show more"}
              </Button>
            </>
          )}
        </Show>
      </ScrollArea>
    </section>
  );
}
