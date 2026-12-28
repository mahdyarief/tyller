import type { ChatAccess_Serialize, ChatSnapshot_Serialize, ContextCompaction, ContextWindow, TurnContext } from "@/core/bindings";
import { compactFormat } from "@/features/agents/usage/usageDisplay";
import { HoverAnchor, HoverPopover } from "@/ui/hover-popover";
import { Progress } from "@/ui/progress";
import { For, Show } from "solid-js";

const format = (n: number) => compactFormat.format(n);

export function contextLabel({ before, after }: ContextCompaction) {
  const title = "Context compacted";
  if (before && after) return `${title} · ${format(before)} → ${format(after)} tokens`;
  if (before) return `${title} · ${format(before)} tokens before`;
  if (after) return `${title} · ${format(after)} tokens after`;
  return title;
}

export function Compactions(props: { context?: TurnContext | null }) {
  return (
    <For each={props.context?.compactions ?? []}>
      {(entry) => <p class="text-xs text-koma-dim">{contextLabel(entry)}</p>}
    </For>
  );
}

export function measuredWindow(
  snapshot: ChatSnapshot_Serialize,
  access?: ChatAccess_Serialize | null,
  live?: TurnContext | null,
) {
  if (access?.pending) return;
  if (snapshot.activeTurn) return live?.window;
  // A newer turn without a measurement invalidates the previous reading.
  for (let i = snapshot.page.records.length - 1; i >= 0; i--) {
    const { item, seq, engine, model } = snapshot.page.records[i];
    if (item.kind === "newConversation" || item.kind === "engineChanged" || seq <= (access?.choiceRevision ?? 0)) return;
    if (item.kind !== "turn") continue;
    if (engine !== snapshot.engine || (access && (access.active.agentId !== engine || access.active.modelId !== model))) return;
    return item.context?.window;
  }
}

const short = (tokens: number) => format(tokens).toLowerCase();
const ratio = (w: ContextWindow) => `${short(w.used)}/${short(w.size)}`;

function ContextCard(props: { value: ContextWindow }) {
  const rows = (deferred: boolean) => (props.value.categories ?? [])
    .filter(row => !!row.isDeferred === deferred)
    .sort((a, b) => b.tokens - a.tokens);
  const share = (tokens: number) => {
    const percent = tokens * 100 / props.value.size;
    return percent > 0 && percent < 0.1 ? "<0.1%" : `${+percent.toFixed(1)}%`;
  };
  return (
    <div class="font-[family-name:'Inter_Variable',sans-serif] max-h-[70dvh] overflow-y-auto p-3 text-xs leading-5 tabular-nums">
      <div class="flex justify-between font-medium">
        <span>Context</span><span>{ratio(props.value)}</span>
      </div>
      <Progress class="mt-1.5 mb-2 h-1 bg-foreground/10" aria-label="Context used" value={props.value.used} max={props.value.size} />
      <Show when={!props.value.categories?.length}>
        <p class="text-muted-foreground">From the last request.</p>
      </Show>
      <For each={rows(false)}>
        {(row) => (
          <div class="flex justify-between gap-2">
            <span class="truncate text-muted-foreground">{row.name}</span><span>{share(row.tokens)}</span>
          </div>
        )}
      </For>
      <Show when={rows(true).length > 0}>
        <p class="mt-2 mb-1 border-t pt-2 text-balance leading-4 text-muted-foreground">Loaded on demand. Not counted in the used total.</p>
        <For each={rows(true)}>
          {(row) => (
            <div class="flex justify-between gap-2">
              <span class="truncate text-muted-foreground">{row.name.replace(/ \(deferred\)$/, "")}</span>
              <span>{short(row.tokens)}</span>
            </div>
          )}
        </For>
      </Show>
    </div>
  );
}

export function ContextRing(props: { value?: ContextWindow | null }) {
  return (
    <Show when={props.value}>
      {(w) => (
        <HoverPopover label="Context" class="max-w-[calc(100vw-24px)]" trigger={(anchor) => (
          <HoverAnchor as="button" type="button"
            class="relative hit-area [--hit-width:32px] grid size-6 shrink-0 place-items-center text-koma-dim"
            aria-label={`Context ${ratio(w())}`} aria-expanded={anchor.open ? "true" : "false"} aria-controls={anchor.id}
            onPointerDown={(event: PointerEvent) => event.preventDefault()}
            onPointerEnter={anchor.enter} onPointerLeave={anchor.leave}
            onFocus={anchor.show} onBlur={anchor.leave} onClick={anchor.show}>
            <svg class={w().used >= w().size * 0.9 ? "size-4 text-destructive" : "size-4"}
              aria-hidden="true" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2.5">
              <circle cx="10" cy="10" r="8" opacity=".25" />
              <circle cx="10" cy="10" r="8" pathLength="100" transform="rotate(-90 10 10)"
                stroke-dasharray={`${100 * w().used / w().size} 100`} />
            </svg>
          </HoverAnchor>
        )}>
          <ContextCard value={w()} />
        </HoverPopover>
      )}
    </Show>
  );
}
