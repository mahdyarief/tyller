import { Icon } from "@/ui/icon";
import { BotIcon, ChatGptIcon, ClaudeIcon, GoogleGeminiIcon, Tick02Icon } from "@hugeicons/core-free-icons";
import { For, Show } from "solid-js";

export function ReadyDot(props: { ready: boolean }) {
  return <span aria-hidden="true" class={`size-1.5 shrink-0 rounded-full ${props.ready ? "bg-koma-accent" : "bg-destructive"}`} />;
}

function glyph(id: string) {
  switch (id) {
    case "codex": return ChatGptIcon;
    case "claude": return ClaudeIcon;
    case "gemini": return GoogleGeminiIcon;
    default: return BotIcon;
  }
}

export function ChoiceList(props: {
  label: "Agent" | "Model";
  value: string;
  options: { value: string; label: string; reason?: string }[];
  disabled?: boolean;
  remedy?: (id: string) => (() => void) | undefined;
  change: (id: string) => void;
}) {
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
    <fieldset class="min-w-0">
      <legend class="px-2.5 py-1 text-koma-dim">{props.label}</legend>
      <div class="max-h-52 overflow-y-auto">
        <For each={props.options}>
          {(item) => (
            <button
              type="button"
              class="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs font-medium outline-hidden select-none hover:bg-accent hover:text-accent-foreground focus:bg-accent focus:text-accent-foreground disabled:opacity-60 max-sm:min-h-11"
              aria-label={`${props.label} ${item.label}${item.reason ? ` · ${item.reason}` : ""}`}
              aria-pressed={item.value === props.value ? "true" : "false"}
              data-name={item.label}
              disabled={props.disabled || (!!item.reason && !props.remedy?.(item.value))}
              onKeyDown={navigate}
              onClick={() => { if (item.reason) return props.remedy?.(item.value)?.(); if (item.value !== props.value) props.change(item.value); }}
            >
              <Show when={props.label === "Agent"}>
                <Icon icon={glyph(item.value)} class="shrink-0" size={14} />
                <ReadyDot ready={!item.reason} />
              </Show>
              <span class="min-w-0 flex-1 [overflow-wrap:anywhere]">
                {item.label}{item.reason ? ` · ${item.reason}` : ""}
              </span>
              <Show when={item.value === props.value}>
                <Icon icon={Tick02Icon} size={14} strokeWidth={2} class="shrink-0" />
              </Show>
            </button>
          )}
        </For>
      </div>
    </fieldset>
  );
}
