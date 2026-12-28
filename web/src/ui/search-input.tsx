import { Icon } from "@/ui/icon";
import { Input } from "@/ui/input";
import { Cancel01Icon, Search01Icon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";

export function SearchInput(props: {
  "aria-label": string;
  placeholder: string;
  value: string;
  onValue: (text: string) => void;
  onKeyDown?: (event: KeyboardEvent) => void;
  ref?: (element: HTMLInputElement) => void;
  disabled?: boolean;
}) {
  let input!: HTMLInputElement;
  function clear() {
    props.onValue("");
    input.focus();
  }
  return (
    <div class="relative w-full min-w-0">
      <Icon icon={Search01Icon} size={14} class="pointer-events-none absolute top-1/2 left-2 -translate-y-1/2 text-muted-foreground" />
      <Input
        ref={el => { input = el; props.ref?.(el); }}
        type="search"
        aria-label={props["aria-label"]}
        placeholder={props.placeholder}
        disabled={props.disabled}
        class="px-7 pointer-coarse:pr-11 [&::-webkit-search-cancel-button]:appearance-none"
        value={props.value}
        onInput={event => props.onValue(event.currentTarget.value)}
        onKeyDown={event => {
          if (event.isComposing) return;
          if (event.key === "Escape" && props.value) {
            event.preventDefault();
            event.stopPropagation();
            clear();
          } else props.onKeyDown?.(event);
        }}
      />
      <Show when={props.value}>
        <button
          type="button"
          aria-label="Clear search"
          disabled={props.disabled}
          class="hit-area absolute top-0 right-0 grid size-7 place-items-center rounded-md text-muted-foreground hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring pointer-coarse:right-2"
          onClick={clear}
        >
          <Icon icon={Cancel01Icon} size={13} strokeWidth={2} />
        </button>
      </Show>
    </div>
  );
}
