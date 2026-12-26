import { cn } from "@/core/utils";
import { Icon } from "@/ui/icon";
import { UnfoldMoreIcon } from "@hugeicons/core-free-icons";
import type { JSX } from "@solidjs/web";
import {
  createMemo,
  createSignal,
  createUniqueId,
  Loading,
  lazy,
  Show,
} from "solid-js";

const SelectSurface = lazy(() => import("@/ui/select-surface"), {
  export: "SelectSurface",
});

export type SelectOption<T> = {
  value: T;
  label: string;
  disabled?: boolean;
  separatorBefore?: boolean;
  /** Shown before the label, in the button and in the list. */
  icon?: () => JSX.Element;
};

function keyFor(value: string | number) {
  return `${typeof value}:${value}`;
}

export function Select<T extends string | number>(props: {
  label: string;
  value: T;
  options: readonly SelectOption<T>[];
  onChange: (value: T) => void;
  class?: string;
  itemClass?: string;
  describedBy?: string;
  disabled?: boolean;
}) {
  const id = createUniqueId();
  let anchor!: HTMLButtonElement;
  const [open, setOpen] = createSignal(false);
  const selected = (): SelectOption<T> =>
    props.options.find(({ value }) => value === props.value) ?? {
      value: props.value,
      label: String(props.value),
    };
  const options = createMemo(() => {
    const choices = props.options.map((option) => ({
      ...option,
      value: keyFor(option.value),
    }));
    const current = selected();
    if (!choices.some(({ value }) => value === keyFor(current.value))) {
      choices.unshift({ ...current, value: keyFor(current.value) });
    }
    return choices;
  });
  const selectedOption = () => ({ ...selected(), value: keyFor(props.value) });
  return (
    <>
      <button
        ref={anchor}
        type="button"
        disabled={props.disabled}
        aria-label={`${props.label} ${selected().label}`}
        aria-describedby={props.describedBy}
        aria-haspopup="listbox"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={open() ? id : undefined}
        data-slot="select-trigger"
        class={cn(
          "hit-area relative flex h-7 w-fit shrink-0 items-center justify-between gap-1.5 rounded-md border border-transparent bg-input/50 px-2.5 text-xs whitespace-nowrap transition-[color,box-shadow,background-color] outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/30 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40",
          props.class,
        )}
        onClick={() => setOpen(!open())}
        onKeyDown={(event) => {
          if (event.key === "Escape" && open()) {
            event.preventDefault();
            setOpen(false);
          } else if (
            ["Enter", " ", "ArrowDown", "ArrowUp"].includes(event.key)
          ) {
            event.preventDefault();
            setOpen(true);
          }
        }}
      >
        <span class="flex min-w-0 items-center gap-1.5">
          {selected().icon?.()}
          <span data-slot="select-value" class="min-w-0 truncate">
            {selected().label}
          </span>
        </span>
        <Icon
          icon={UnfoldMoreIcon}
          size={14}
          strokeWidth={2}
          class="pointer-events-none shrink-0 text-muted-foreground"
        />
      </button>
      <Show when={open() && !props.disabled}>
        <Loading>
          <SelectSurface
            id={id}
            label={props.label}
            anchor={anchor}
            itemClass={props.itemClass}
            options={options()}
            selected={selectedOption()}
            onClose={() => setOpen(false)}
            onChange={(key) => {
              const option = props.options.find(
                ({ value }) => keyFor(value) === key,
              );
              if (option) props.onChange(option.value);
            }}
          />
        </Loading>
      </Show>
    </>
  );
}
