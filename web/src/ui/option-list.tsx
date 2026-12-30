import { cn } from "@/core/utils";
import type { JSX } from "@solidjs/web";
import { For, Show } from "solid-js";
import { Button } from "./button";

export type Option = { label: string; recommended?: boolean };

/** The number is no part of the button's name. */
const ROW =
  "grid h-auto min-h-9 w-full grid-cols-[1.25rem_minmax(0,1fr)_auto] justify-start gap-x-2.5 rounded-none border-0 border-t border-border px-2.5 py-1.5 text-left text-[13px]/5 whitespace-normal wrap-anywhere transition-colors max-sm:min-h-11 pointer-coarse:min-h-11 before:grid before:size-5 before:place-items-center before:rounded-sm before:bg-foreground/8 before:text-[11px] before:text-muted-foreground before:tabular-nums before:content-[attr(data-number)/''] hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset active:bg-foreground/15 active:not-aria-[haspopup]:translate-y-0 first:border-t-0 dark:hover:bg-foreground/5 dark:active:bg-foreground/15";
const FIRST =
  "bg-foreground/8 font-semibold before:bg-primary before:text-primary-foreground hover:bg-foreground/12 active:bg-foreground/20 dark:hover:bg-foreground/12 dark:active:bg-foreground/20";

/** Numbered answers to a question: as wide as its place, every row as high as the highest. */
export function OptionList(props: {
  label: string;
  options: Option[];
  disabled?: boolean;
  class?: string;
  ref?: JSX.IntrinsicElements["div"]["ref"];
  onPick: (index: number) => void;
}) {
  return (
    <div
      ref={props.ref}
      role="group"
      aria-label={props.label}
      class={cn(
        "grid w-full min-w-0 auto-rows-fr gap-y-0! overflow-hidden rounded-md border border-border font-[system-ui,sans-serif]",
        props.class,
      )}
    >
      <For each={props.options} keyed={false}>
        {(option, index) => (
          <Button
            type="button"
            variant="ghost"
            class={cn(ROW, option().recommended && FIRST)}
            data-number={index + 1}
            disabled={props.disabled}
            onClick={() => props.onPick(index)}
          >
            <span>{option().label}</span>
            <Show when={option().recommended}>
              {" "}
              <span class="text-[11px] font-medium text-muted-foreground">Recommended</span>
            </Show>
          </Button>
        )}
      </For>
    </div>
  );
}
