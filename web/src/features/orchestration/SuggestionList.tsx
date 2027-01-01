import { cn } from "@/core/utils";
import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { For, Show } from "solid-js";
import {
  createDismissals,
  pickSuggestions,
  type rankSuggestions,
  type Suggestion,
} from "./taskSuggestionModel";

/** The best few of the ranked tasks. Without any it takes no space. */
export function SuggestionList(props: {
  ranked: ReturnType<typeof rankSuggestions>;
  onOpen: (item: Suggestion) => void;
  covered?: (item: Suggestion) => boolean;
  /** Side by side in one row; a narrow screen scrolls it sideways. */
  inline?: boolean;
  /** Names the Space of each task. */
  spaceName?: (space: string) => string | undefined;
}) {
  let box: HTMLElement | undefined;
  const { dismissed, dismiss } = createDismissals();
  const shown = () =>
    pickSuggestions(
      props.ranked.filter((item) => !props.covered?.(item)),
      dismissed(),
    );
  function remove(item: Suggestion) {
    dismiss(item, props.ranked);
    const page = box?.parentElement;
    setTimeout(() =>
      (box?.isConnected ? box : page)?.querySelector("button")?.focus(),
    );
  }
  return (
    <Show when={shown().length > 0}>
      <section
        ref={(el) => {
          box = el;
        }}
        aria-label="Suggestions"
        class={cn(
          "min-w-0 rounded-md border border-koma-border px-2.5",
          props.inline ? "flex shrink-0 items-center gap-3 py-0.5" : "py-1.5",
        )}
      >
        <p
          class={cn(
            "text-xs font-semibold text-koma-dim",
            props.inline && "shrink-0 max-md:sr-only",
          )}
        >
          Suggested next
        </p>
        <ul
          class={cn(
            props.inline && "flex min-w-0 flex-1 gap-3 overflow-x-auto",
          )}
        >
          <For each={shown()} keyed={(item) => item.key}>
            {(item) => {
              const name = () => `#${item().task.id} ${item().task.title}`;
              const space = () => props.spaceName?.(item().space);
              const label = () =>
                space() ? `${name()} in ${space()}` : name();
              return (
                <li
                  class={cn(
                    "flex min-h-9 min-w-0 items-center gap-2 pointer-coarse:min-h-11",
                    props.inline && "flex-1 gap-1 max-md:min-w-64",
                  )}
                >
                  <div class="min-w-0 flex-1">
                    <p class="text-[0.8125rem]/5 text-koma-fg wrap-anywhere">
                      {name()}
                    </p>
                    <p class="text-xs text-koma-dim wrap-anywhere">
                      {[space(), item().why].filter(Boolean).join(" · ")}
                    </p>
                  </div>
                  <Button
                    size="sm"
                    variant="ghost"
                    class="max-sm:min-h-11 pointer-coarse:min-h-11"
                    aria-label={`Open ${label()}`}
                    onClick={() => props.onOpen(item())}
                  >
                    Open
                  </Button>
                  <IconButton
                    label={`Dismiss ${label()}`}
                    icon={Cancel01Icon}
                    variant="plain"
                    class="pointer-coarse:hit-slot"
                    onClick={() => remove(item())}
                  />
                </li>
              );
            }}
          </For>
        </ul>
      </section>
    </Show>
  );
}
