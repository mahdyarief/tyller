import { Icon } from "@/ui/icon";
import { Input } from "@/ui/input";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Tick02Icon } from "@hugeicons/core-free-icons";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";

export function ReadyDot(props: { ready: boolean }) {
  return <span aria-hidden="true" class={`size-1.5 shrink-0 rounded-full ${props.ready ? "bg-koma-accent" : "bg-destructive"}`} />;
}

export function modelFilter(query: string) {
  const words = query.toLowerCase().split(/[\s/._:-]+/).filter(Boolean);
  return (option: { value: string; label: string }) => {
    if (!option.value) return true;
    const text = `${option.label} ${option.value}`.toLowerCase();
    return words.every(word => text.includes(word));
  };
}

export function ChoiceList(props: {
  label: "Agent" | "Model";
  value: string;
  options: { value: string; label: string; reason?: string }[];
  disabled?: boolean;
  change: (id: string) => void;
}) {
  let list!: HTMLDivElement;
  let field: HTMLInputElement | undefined;
  const [query, setQuery] = createSignal("");
  // Seven models plus CLI default exceed the 208px desktop list.
  const searchable = () => props.label === "Model" && props.options.length > 7;
  const filtered = createMemo(() => searchable() && query()
    ? props.options.filter(modelFilter(query())) : props.options);
  const count = () => filtered().length - 1;
  createEffect(
    () => ({ rows: filtered(), value: props.value, disabled: props.disabled, query: query() }),
    ({ query }) => {
      if (props.label !== "Model" || list.contains(document.activeElement)) return;
      const selected = list.querySelector<HTMLButtonElement>('[aria-pressed="true"]');
      list.scrollTop = !query && selected
        ? Math.max(0, selected.offsetTop - (list.clientHeight - selected.offsetHeight) / 2)
        : 0;
    },
  );
  function fromSearch(event: KeyboardEvent) {
    if (event.isComposing || event.altKey || event.metaKey || event.ctrlKey) return;
    if (event.key === "Enter") event.preventDefault();
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const rows = list.querySelectorAll<HTMLButtonElement>("button:enabled");
    const first = query() && rows.length > 1 ? 1 : 0;
    rows[event.key === "ArrowDown" ? first : rows.length - 1]?.focus();
  }
  let prefix = "";
  let last = 0;
  function navigate(event: KeyboardEvent & { currentTarget: HTMLButtonElement }) {
    if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return;
    const list = event.currentTarget.parentElement;
    if (!list) return;
    const rows = Array.from(list.querySelectorAll<HTMLButtonElement>("button:enabled"));
    const index = rows.indexOf(event.currentTarget);
    let next: HTMLButtonElement | undefined;
    switch (event.key) {
      case "Home": next = rows[0]; break;
      case "End": next = rows.at(-1); break;
      case "ArrowDown": next = rows[(index + 1) % rows.length]; break;
      case "ArrowUp": next = rows.at(index - 1); break;
      default: {
        if (event.key.length !== 1 || event.key === " ") return;
        const key = event.key.toLowerCase();
        prefix = event.timeStamp - last > 500 || prefix === key ? key : prefix + key;
        last = event.timeStamp;
        next = [...rows.slice(index + 1), ...rows.slice(0, index + 1)]
          .find(row => row.dataset.name?.toLowerCase().startsWith(prefix));
      }
    }
    event.preventDefault();
    next?.focus();
  }
  return (
    <fieldset class="min-w-0" onKeyDown={event => {
      if (event.key !== "Escape" || !query() || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      setQuery("");
      field?.focus();
    }}>
      <legend class="px-2.5 py-1 text-koma-dim">{props.label}</legend>
      <Show when={searchable()}>
        <div class="px-1 pb-1">
          <Input type="search" ref={el => { field = el; }}
            aria-label="Search models" placeholder="Search models..."
            value={query()} onInput={event => setQuery(event.currentTarget.value)}
            onKeyDown={fromSearch} />
          <p role="status" aria-live="polite" class={count() ? "sr-only" : "px-1.5 pt-1 text-koma-dim"}>
            {count() ? `${count()} ${count() === 1 ? "model" : "models"}` : "No models match"}
          </p>
        </div>
      </Show>
      <div ref={list} class={`relative max-h-52 overflow-y-auto ${props.label === "Agent"
        ? "[@media(480px<height<=650px)]:max-h-22 [@media(max-height:480px)]:max-h-11"
        : "[@media(480px<height<=650px)]:max-h-32 [@media(max-height:480px)]:max-h-22"}`}>
        <For each={filtered()} keyed={item => item.value}>
          {(item) => (
            <button
              type="button"
              class="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs font-medium outline-hidden select-none hover:bg-accent hover:text-accent-foreground focus:bg-accent focus:text-accent-foreground disabled:opacity-60 max-sm:min-h-11"
              aria-label={`${props.label} ${item().label}${item().reason ? ` · ${item().reason}` : ""}`}
              aria-pressed={item().value === props.value ? "true" : "false"}
              data-name={item().label}
              disabled={props.disabled || !!item().reason}
              onKeyDown={navigate}
              onClick={() => { if (item().value !== props.value) props.change(item().value); }}
            >
              <Show when={props.label === "Agent"}>
                <AgentGlyph agent={item().value} size={14} />
                <ReadyDot ready={!item().reason} />
              </Show>
              <span class="min-w-0 flex-1 [overflow-wrap:anywhere]">
                {item().label}{item().reason ? ` · ${item().reason}` : ""}
              </span>
              <Show when={item().value === props.value}>
                <Icon icon={Tick02Icon} size={14} strokeWidth={2} class="shrink-0" />
              </Show>
            </button>
          )}
        </For>
      </div>
    </fieldset>
  );
}
