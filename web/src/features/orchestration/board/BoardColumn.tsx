import { cn } from "@/core/utils";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { ScrollArea } from "@/ui/scroll-area";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { agentName } from "../AgentSelect";
import { TaskPill } from "../TaskPill";
import { formatTaskTime } from "../TaskRowModel";
import { type BoardCard, type COLUMNS, cardLabel } from "./boardState";

const PAGE = 50;

function Card(props: {
  card: BoardCard;
  attention: boolean;
  showSpace: boolean;
  opening: boolean;
  now: number;
  open: (card: BoardCard) => void;
}) {
  const task = () => props.card.task;
  const about = createUniqueId();
  return (
    <li
      data-board-card={props.card.key}
      class={cn(
        "relative grid min-w-0 gap-1 rounded-md border bg-koma-bg px-2.5 py-2 hover:bg-koma-hover has-focus-visible:border-ring has-focus-visible:ring-3 has-focus-visible:ring-ring/30",
        props.attention ? "border-amber-500/50" : "border-koma-border",
      )}
    >
      {/* The whole card is the target; its name is only the title. */}
      <button
        type="button"
        class="line-clamp-2 min-w-0 text-left text-xs font-medium break-words text-koma-fg outline-none after:absolute after:inset-0"
        aria-describedby={`${about}-agent ${about}`}
        aria-busy={props.opening ? "true" : undefined}
        onClick={() => props.open(props.card)}
      >
        {task().title}
      </button>
      <Show when={task().note}>
        <p class="truncate text-[11px] text-koma-dim">{task().note}</p>
      </Show>
      <Show when={task().agent}>
        {(agent) => (
          <p
            id={`${about}-agent`}
            class="flex min-w-0 items-center gap-1.5 text-[11px] text-koma-dim"
            title={[agent().model, agent().role, agent().coordinator && "Directed by the coordinator"]
              .filter(Boolean)
              .join(" · ")}
          >
            <AgentGlyph agent={agent().provider} size={12} class="shrink-0" />
            <span class="truncate">
              {agent().name} · {agentName(agent().provider)}
            </span>
          </p>
        )}
      </Show>
      <div
        id={about}
        class="flex min-w-0 items-center gap-1.5 text-[11px] text-koma-dim"
      >
        <TaskPill label={cardLabel(task())} />
        <Show when={props.showSpace}>
          <span class="min-w-0 truncate">{props.card.space.name}</span>
        </Show>
        <span class="ml-auto shrink-0 tabular-nums">
          {props.opening
            ? "Opening…"
            : formatTaskTime(task().updatedAt ?? task().createdAt, props.now, false)}
        </span>
      </div>
    </li>
  );
}

export default function BoardColumn(props: {
  column: (typeof COLUMNS)[number];
  cards: readonly BoardCard[];
  /** The one a phone shows. */
  current: boolean;
  showSpace: boolean;
  opening?: string;
  now: number;
  open: (card: BoardCard) => void;
}) {
  const [limit, setLimit] = createSignal(PAGE);
  const attention = () => props.column.id === "needs_you";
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
        <span class="font-normal tabular-nums">{props.cards.length}</span>
      </h3>
      <ScrollArea class="min-h-0 flex-1">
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
                  open={props.open}
                />
              )}
            </For>
          </ul>
          <Show when={props.cards.length > limit()}>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => setLimit((shown) => shown + PAGE)}
            >
              Show {Math.min(PAGE, props.cards.length - limit())} more
            </Button>
          </Show>
        </Show>
      </ScrollArea>
    </section>
  );
}
