import { type AgentInstanceCount } from "@/features/agents";
import { For } from "solid-js";
export const counts = [1, 2, 3, 4] as const;

export function PaneGlyph(props: { count: AgentInstanceCount }) {
  return (
    <span
      aria-hidden="true"
      class={[
        "grid size-3 gap-px rounded-[2px] border border-current/50 p-px",
        props.count > 1 ? "grid-cols-2" : "grid-cols-1",
        props.count > 2 && "grid-rows-2",
      ]}
    >
      <For each={counts.slice(0, props.count)}>
        {(cell) => (
          <span
            class={[
              "rounded-[1px] bg-current opacity-75",
              props.count === 3 && cell === 1 && "row-span-2",
            ]}
          />
        )}
      </For>
    </span>
  );
}
