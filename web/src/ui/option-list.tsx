import { cn } from "@/core/utils";
import type { JSX } from "@solidjs/web";
import { createSignal, For, Show } from "solid-js";
import { Button } from "./button";

export type Option = {
  label: string;
  recommended?: boolean;
  /** Opens a field instead of being an answer, so it needs no Send. */
  opens?: boolean;
};

/** The number is no part of the button's name. */
const ROW =
  "grid h-auto min-h-9 w-full grid-cols-[1.25rem_minmax(0,1fr)] justify-start gap-x-2.5 rounded-none border-0 border-t border-border px-2.5 py-1.5 text-left text-[13px]/5 whitespace-normal wrap-anywhere transition-colors max-sm:min-h-11 pointer-coarse:min-h-11 before:grid before:size-5 before:place-items-center before:rounded-sm before:bg-foreground/8 before:text-[11px] before:text-muted-foreground before:tabular-nums before:content-[attr(data-number)/''] hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset active:bg-foreground/15 active:not-aria-[haspopup]:translate-y-0 first:border-t-0 aria-pressed:bg-foreground/12 aria-pressed:before:bg-primary aria-pressed:before:text-primary-foreground aria-pressed:before:content-['✓'/''] dark:hover:bg-foreground/5 dark:active:bg-foreground/15 dark:aria-pressed:bg-foreground/12";

/** Numbered answers to a question: as wide as its place. A row grows only for its own text.
 * A click or its number chooses one; only Send answer reports it. */
export function OptionList(props: {
  label: string;
  /** The question, for the name of the Send button. */
  question?: string;
  options: Option[];
  disabled?: boolean;
  class?: string;
  ref?: JSX.IntrinsicElements["div"]["ref"];
  onAnswer: (index: number) => void;
}) {
  const [picked, setPicked] = createSignal<number>();
  function pick(index: number) {
    if (props.options[index]?.opens) props.onAnswer(index);
    else setPicked(index);
  }
  return (
    <div
      ref={props.ref}
      role="group"
      aria-label={props.label}
      class="grid min-w-0 gap-2"
      onKeyDown={(event) => {
        if (event.ctrlKey || event.metaKey || event.altKey) return;
        const row = event.currentTarget.querySelector<HTMLButtonElement>(
          `[data-number="${CSS.escape(event.key)}"]:enabled`,
        );
        if (!row) return;
        event.preventDefault();
        row.focus();
        pick(Number(event.key) - 1);
      }}
    >
      <div
        class={cn(
          "@container/options grid w-full min-w-0 gap-y-0! overflow-hidden rounded-md border border-border",
          props.class,
        )}
      >
        <For each={props.options} keyed={false}>
          {(option, index) => (
            <Button
              type="button"
              variant="ghost"
              class={cn(ROW, option().recommended && "font-semibold")}
              data-number={index + 1}
              aria-keyshortcuts={String(index + 1)}
              aria-pressed={option().opens ? undefined : `${picked() === index}`}
              disabled={props.disabled}
              onClick={() => pick(index)}
            >
              <span class="flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-0.5">
                <span class="min-w-0 flex-auto wrap-anywhere">
                  {option().label}
                </span>
                <Show when={option().recommended}>
                  {" "}
                  <span
                    class={cn(
                      "min-w-0 text-xs font-medium text-foreground/80 @max-[21rem]/options:basis-full",
                      option().label.length > 36 && "basis-full",
                    )}
                  >
                    Recommended
                  </span>
                </Show>
              </span>
            </Button>
          )}
        </For>
      </div>
      <Button
        type="button"
        class="justify-self-start max-sm:min-h-11 pointer-coarse:min-h-11"
        aria-label={props.question && `Send answer to ${props.question}`}
        disabled={props.disabled || picked() === undefined}
        onClick={() => {
          const index = picked();
          if (index !== undefined) props.onAnswer(index);
        }}
      >
        Send answer
      </Button>
    </div>
  );
}
