import type { SearchTarget } from "@/core/searchTarget";
import { useCoarsePointer } from "@/core/useNarrowViewport";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { IconButton } from "@/ui/icon-button";
import { Input } from "@/ui/input";
import { Popover } from "@/ui/popover";
import {
  ArrowDown01Icon,
  ArrowUp01Icon,
  Cancel01Icon,
  MoreHorizontalIcon,
  Search01Icon,
} from "@hugeicons/core-free-icons";
import {
  createEffect,
  createSignal,
  type Element,
  onSettled,
  Show,
} from "solid-js";

export function SearchInline(props: {
  tools?: (close: () => void) => Element;
  target?: SearchTarget | null;
  shortcut?: string;
  registerFocus?: (focus: (() => void) | undefined) => void;
}) {
  const [query, setQuery] = createSignal("");
  const [open, setOpen] = createSignal(false);
  const label = () => {
    const base = props.target?.kind === "git-history" ? "Git search" : "Search";
    return props.shortcut ? `${base} (${props.shortcut})` : base;
  };
  // No keyboard to press the shortcut on, and no room for it.
  const coarse = useCoarsePointer();
  let input: HTMLInputElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  const focus = () => {
    if (input?.isConnected) input.focus();
    else if (props.tools) trigger?.click();
    else setOpen(true);
  };

  onSettled(() => {
    const register = props.registerFocus;
    register?.(focus);
    return () => {
      register?.(undefined);
      input = undefined;
    };
  });
  createEffect(
    () => props.target,
    (target) => {
      if (target?.kind === "terminal") setQuery("");
      return () => target?.clearQuery();
    },
  );

  const clear = () => {
    setQuery("");
    props.target?.clearQuery();
  };

  const field = () => (
    <div class="app-search animate-in fade-in-0 duration-150">
      <Icon
        icon={Search01Icon}
        size={13}
        strokeWidth={1.75}
        class="text-muted-foreground"
      />
      <Input
        ref={(element) => {
          input = element;
          if (props.tools) return;
          queueMicrotask(() => {
            if (element.isConnected) element.focus();
          });
        }}
        value={query()}
        placeholder={coarse() ? "Search" : label()}
        aria-label={label()}
        class="bg-muted/80 pr-7 pl-7 placeholder:text-muted-foreground focus-visible:ring-0"
        onInput={(event) => {
          const next = event.currentTarget.value;
          setQuery(next);
          props.target?.setQuery(next);
        }}
        onBlur={() => {
          if (!query()) setOpen(false);
        }}
        onKeyDown={(event) => {
          if (event.isComposing || event.keyCode === 229) return;
          if (event.key === "Enter") {
            event.preventDefault();
            if (!event.currentTarget.value) return;
            const target = props.target;
            if (event.shiftKey)
              target?.findPrevious?.(event.currentTarget.value);
            else target?.findNext?.(event.currentTarget.value);
          } else if (event.key === "Escape") {
            clear();
            if (props.tools) return;
            event.preventDefault();
            setOpen(false);
            props.target?.focus();
          }
        }}
      />
      <Show when={query()}>
        <button
          type="button"
          onClick={() => {
            clear();
            input?.focus();
          }}
          class="rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
          aria-label="Clear search"
        >
          <Icon icon={Cancel01Icon} size={11} strokeWidth={2} />
        </button>
      </Show>
    </div>
  );

  const navigation = () => (
    <Show when={query() && props.target?.kind === "terminal"}>
      <div
        class={[
          "flex items-center justify-end",
          !props.tools &&
            "absolute right-0 top-full z-20 rounded-md bg-popover max-sm:mt-11",
        ]}
      >
        <IconButton
          class="pointer-coarse:hit-slot"
          label="Previous match"
          icon={ArrowUp01Icon}
          onClick={() => props.target?.findPrevious?.(query())}
        />
        <IconButton
          class="pointer-coarse:hit-slot"
          label="Next match"
          icon={ArrowDown01Icon}
          onClick={() => props.target?.findNext?.(query())}
        />
      </div>
    </Show>
  );
  return (
    <Show
      when={props.tools}
      fallback={
        <div class={["search-slot", open() && "expanded"]}>
          <Show
            when={open()}
            fallback={
              <Button
                variant="ghost"
                size="icon"
                class="text-muted-foreground hover:bg-accent hover:text-foreground"
                onClick={focus}
                title={label()}
                aria-label={label()}
              >
                <Icon icon={Search01Icon} size={15} strokeWidth={1.75} />
              </Button>
            }
          >
            {field()}
            <Show when={coarse()}>{navigation()}</Show>
          </Show>
        </div>
      }
    >
      <Popover
        label="Search and tools"
        align="end"
        initialFocus="input"
        class="w-56 gap-0 p-1 compact-menu"
        trigger={(t) => (
          <Button
            ref={trigger}
            variant="ghost"
            size="icon"
            class="header-action"
            aria-label="Search and tools"
            title="Search and tools"
            aria-haspopup="dialog"
            aria-expanded={t.open() ? "true" : "false"}
            aria-controls={t.open() ? t.id : undefined}
            onClick={t.toggle}
          >
            <Icon icon={MoreHorizontalIcon} size={16} />
          </Button>
        )}
      >
        {(close) => (
          <>
            {field()}
            {navigation()}
            {props.tools?.(close)}
          </>
        )}
      </Popover>
    </Show>
  );
}
