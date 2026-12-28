import { cn } from "@/core/utils";
import { Button } from "@/ui/button";
import { For, Show } from "solid-js";
import type { BoardCoordinator } from "./boardRequests";
import { coordinatorText, countTasks, type Shown } from "./boardState";

const DOT: Record<BoardCoordinator["state"], string> = {
  idle: "border border-koma-dim",
  queued: "bg-koma-dim",
  working: "bg-sidebar-ring motion-safe:animate-pulse",
  waiting: "bg-amber-500",
  failed: "bg-red-700 dark:bg-red-500",
};

function Tile(props: {
  name: string;
  boards: readonly Shown[];
  coordinator?: BoardCoordinator;
  pressed: boolean;
  now: number;
  onClick: () => void;
}) {
  const count = () => countTasks(props.boards);
  return (
    <Button
      variant="outline"
      aria-pressed={props.pressed ? "true" : "false"}
      class={cn(
        "h-auto min-h-11 max-w-60 flex-col items-start justify-start gap-0.5 px-2.5 py-1.5 text-[11px] font-normal text-koma-dim",
        props.pressed && "border-ring bg-koma-hover",
      )}
      onClick={() => props.onClick()}
    >
      <span class="max-w-full truncate text-xs font-medium text-koma-fg">
        {props.name}
      </span>
      <span class="tabular-nums">
        {count().running} running ·{" "}
        <span class={count().needsYou ? "font-medium text-amber-800 dark:text-amber-300" : ""}>
          {count().needsYou} {count().needsYou === 1 ? "needs" : "need"} you
        </span>
        {props.boards.length === 1 && props.boards[0].space.window && " · other window"}
      </span>
      <Show when={props.coordinator}>
        {(coordinator) => (
          <span class="flex max-w-full items-center gap-1.5">
            <span
              aria-hidden="true"
              data-state={coordinator().state}
              class={cn("size-2 shrink-0 rounded-full", DOT[coordinator().state])}
            />
            <span class="truncate tabular-nums">
              Coordinator {coordinatorText(coordinator(), props.now)}
            </span>
          </span>
        )}
      </Show>
    </Button>
  );
}

/** One tile per readable Space, to see all at once and to filter by one. */
export default function SpaceTiles(props: {
  boards: readonly Shown[];
  filter: string;
  now: number;
  choose: (spaceId: string) => void;
}) {
  return (
    <fieldset
      aria-label="Spaces"
      class="flex max-h-40 min-w-0 shrink-0 gap-1.5 overflow-auto p-0.5 md:flex-wrap"
    >
      <Show when={props.boards.length > 1 || props.filter}>
        <Tile
          name="All Spaces"
          boards={props.boards}
          pressed={!props.filter}
          now={props.now}
          onClick={() => props.choose("")}
        />
      </Show>
      <For each={props.boards} keyed={(board) => board.space.key}>
        {(board) => (
          <Tile
            name={board().space.name}
            boards={[board()]}
            coordinator={board().reply?.coordinator}
            pressed={props.filter === board().space.spaceId}
            now={props.now}
            onClick={() => props.choose(board().space.spaceId)}
          />
        )}
      </For>
    </fieldset>
  );
}
