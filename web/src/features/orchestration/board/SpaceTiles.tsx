import { Button } from "@/ui/button";
import { createMemo, For, Show } from "solid-js";
import type { BoardCoordinator } from "./boardRequests";
import {
  coordinatorText,
  countTasks,
  needsYouLabel,
  type Shown,
} from "./boardState";

function Tile(props: {
  name: string;
  boards: readonly Shown[];
  coordinator?: BoardCoordinator;
  pressed: boolean;
  now: number;
  onClick: () => void;
}) {
  const count = createMemo(() => countTasks(props.boards));
  return (
    <Button
      variant="outline"
      aria-pressed={props.pressed ? "true" : "false"}
      class="board-space menu-row"
      onClick={() => props.onClick()}
    >
      <span class="max-w-full text-xs font-medium text-koma-fg">
        {props.name}
      </span>
      <span class="tabular-nums">
        {count().running} running ·{" "}
        <span
          class={
            count().needsYou || count().failed
              ? "font-medium text-amber-800 dark:text-amber-300"
              : ""
          }
        >
          {needsYouLabel(count())}
        </span>
        {props.boards.length === 1 &&
          props.boards[0].space.window &&
          " · other window"}
      </span>
      <Show when={props.coordinator}>
        {(coordinator) => (
          <span class="flex max-w-full items-center gap-1.5">
            <span
              aria-hidden="true"
              data-state={coordinator().state}
              class="board-state"
            />
            <span class="tabular-nums">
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
    <fieldset aria-label="Spaces" class="grid min-w-0 gap-1.5 p-0.5 max-md:gap-0.5 pointer-coarse:gap-0.5">
      <Tile
        name="All Spaces"
        boards={props.boards}
        pressed={!props.filter}
        now={props.now}
        onClick={() => props.choose("")}
      />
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
