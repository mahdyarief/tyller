import { cn } from "@/core/utils";
import { Kbd } from "@/ui/kbd";
import { floatingSurface } from "@/ui/popover-styles";
import { createMemo, For, Show } from "solid-js";

export const tooltipSurface = cn(
  floatingSurface,
  "pointer-events-none z-[10000] w-max max-w-[min(320px,100vw-16px)] max-h-(--kb-popper-content-available-height) overflow-hidden px-2.5 py-1.5 font-[family-name:'Inter_Variable',sans-serif] text-[11.5px] leading-4 font-normal whitespace-pre-wrap wrap-anywhere select-none motion-reduce:animate-none",
);

const shortcut =
  /\s+\(((?:(?:Ctrl|Alt|Shift|Meta|Cmd)\+)+(?:[A-Z0-9]|F(?:[1-9]|1[0-2])|Enter|Tab|Space|Escape|Backspace|Delete|Arrow(?:Up|Down|Left|Right)))\)$/i;

export function TooltipText(props: { text: string }) {
  const lines = createMemo(() => props.text.split(/\r?\n/));
  return (
    <For each={lines()}>
      {(line, index) => {
        const keys = shortcut.exec(line);
        return (
          <div
            class={
              lines().length > 1 && index() === 0
                ? "mb-1 text-[11px] font-medium text-muted-foreground"
                : "min-h-4 [&+&]:mt-1"
            }
          >
            {keys ? line.slice(0, keys.index) : line}
            <Show when={keys}>
              {(match) => (
                <Kbd class="ml-2 h-4.5 align-middle text-[11px]">
                  {match()[1]}
                </Kbd>
              )}
            </Show>
          </div>
        );
      }}
    </For>
  );
}
