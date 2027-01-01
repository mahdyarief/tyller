import { ToggleGroup, ToggleGroupItem } from "@/ui/toggle-group";
import { For } from "solid-js";
import { needsText } from "../waitingLabel";
import { COLUMNS, type ColumnId, type projectBoard } from "./boardState";

export default function BoardTabs(props: {
  column: ColumnId;
  columns: ReturnType<typeof projectBoard>;
  older: boolean;
  pick: (id: ColumnId) => void;
}) {
  return (
    <ToggleGroup
      type="single"
      aria-label="Column"
      class="hidden w-full shrink-0 flex-wrap items-stretch border-b border-koma-border px-2 text-koma-dim max-md:flex"
      spacing={1}
      value={props.column}
      onValueChange={(value) => {
        if (value) props.pick(value as ColumnId);
      }}
    >
      <For each={COLUMNS}>
        {(item) => (
          <ToggleGroupItem value={item.id} class="rounded-none">
            {item.label}{" "}
            <span
              class={
                item.id === "needs_you" && props.columns.needs_you.length
                  ? "rounded bg-(--board-decision) px-1.5 font-bold text-koma-bg tabular-nums"
                  : "tabular-nums"
              }
            >
              {item.id === "needs_you"
                ? needsText(props.columns.needs_you.map((card) => card.task))
                : props.columns[item.id].length}
              {item.id === "done" && props.older ? "+" : ""}
            </span>
          </ToggleGroupItem>
        )}
      </For>
    </ToggleGroup>
  );
}
