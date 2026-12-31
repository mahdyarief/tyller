import type { ChatAccess_Serialize, ChatSnapshot_Serialize, ContextCompaction, ContextWindow, TurnContext } from "@/core/bindings";
import { compactFormat } from "@/features/agents/usage/usageDisplay";
import { HoverAnchor, HoverPopover } from "@/ui/hover-popover";
import { Progress } from "@/ui/progress";
import { createMemo, For, Show } from "solid-js";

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

type Reading = { seq: number; window?: ContextWindow; lastKnown?: boolean };

const valid = (w?: ContextWindow | null) =>
  w && w.used > 0 && w.used <= w.size ? w : undefined;

/** The newest reading, or the record that ended the previous one. */
export function measuredWindow(
  { activeTurn, engine: chosen, page: { records } }: ChatSnapshot_Serialize,
  access?: ChatAccess_Serialize | null,
  live?: TurnContext | null,
): Reading | undefined {
  // Without a new size, a compaction makes the old reading wrong, not just old.
  const read = (seq: number, context?: TurnContext | null, lastKnown?: boolean) => {
    const window = valid(context?.window);
    if (window || context?.compactions.length) return { seq, window, lastKnown };
  };
  const now = activeTurn && read((records.at(-1)?.seq ?? 0) + 1, live);
  if (now) return now;
  let lastKnown = !!activeTurn;
  for (let i = records.length - 1; i >= 0; i--) {
    const { item, seq, engine, model } = records[i];
    if (item.kind === "newConversation" || item.kind === "engineChanged" || seq <= (access?.choiceRevision ?? 0)) return { seq };
    if (item.kind !== "turn") continue;
    if (engine !== chosen || (access && (access.active.agentId !== engine || access.active.modelId !== model))) return { seq };
    const found = read(seq, item.context, lastKnown);
    if (found) return found;
    lastKnown = true;
  }
}

/** Keeps the last live reading of this chat, session and model. */
export function contextReading(view: {
  snapshot: () => ChatSnapshot_Serialize | undefined;
  access: () => ChatAccess_Serialize | undefined;
  progress: () => { context?: TurnContext | null } | undefined;
}) {
  let kept: (Reading & { key: string }) | undefined;
  return createMemo((): Reading | undefined => {
    const snapshot = view.snapshot(), access = view.access();
    if (!snapshot) return;
    const { activationEpoch, generation } = snapshot.change;
    const key = JSON.stringify([snapshot.chats?.current, activationEpoch, generation, snapshot.engine, access?.choiceRevision, access?.active]);
    if (kept?.key !== key) kept = undefined;
    if (access?.pending) return;
    const found = measuredWindow(snapshot, access, view.progress()?.context);
    if (found?.window && !found.lastKnown)
      kept = { ...found, key, seq: snapshot.page.records.at(-1)?.seq ?? 0 };
    else if (kept && !(found && found.seq > kept.seq)) return { ...kept, lastKnown: true };
    return found;
  });
}

const short = (tokens: number) => format(tokens).toLowerCase();
const ratio = (w: ContextWindow) => `${short(w.used)}/${short(w.size)}`;

function ContextCard(props: { value: ContextWindow; lastKnown?: boolean }) {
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
        <span>Context{props.lastKnown && " · Last known"}</span><span>{ratio(props.value)}</span>
      </div>
      <Progress class="mt-1.5 mb-2 h-1 bg-foreground/10" aria-label="Context used" value={props.value.used} max={props.value.size} />
      <Show when={props.lastKnown || !props.value.categories?.length}>
        <p class="text-muted-foreground">{props.lastKnown ? "Waiting for a new reading." : "From the last request."}</p>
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

/** Always in the composer: a dash without a reading, clock hands on an old one. */
export function ContextRing(props: { reading?: Reading }) {
  const w = () => props.reading?.window;
  const old = () => props.reading?.lastKnown;
  return (
    <HoverPopover label="Context" class="max-w-[calc(100vw-24px)]" trigger={(anchor) => (
      <HoverAnchor as="button" type="button"
        class="relative hit-area [--hit-width:32px] grid size-6 shrink-0 place-items-center text-koma-dim"
        aria-label={`Context ${w() ? ratio(w()!) + (old() ? ", last known" : "") : "unknown"}`} aria-expanded={anchor.open ? "true" : "false"} aria-controls={anchor.id}
        onPointerDown={(event: PointerEvent) => event.preventDefault()}
        onPointerEnter={anchor.enter} onPointerLeave={anchor.leave}
        onFocus={anchor.show} onBlur={anchor.leave} onClick={anchor.show}>
        <Show when={w()} fallback="—">
          {(w) => (
            <svg class={w().used >= w().size * 0.9 ? "size-4 text-destructive" : "size-4"}
              aria-hidden="true" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2.5">
              <circle cx="10" cy="10" r="8" opacity=".25" />
              <circle cx="10" cy="10" r="8" pathLength="100" transform="rotate(-90 10 10)"
                stroke-dasharray={`${100 * w().used / w().size} 100`} />
              <Show when={old()}><path d="M10 6v4l3 2" stroke-width="1.5" /></Show>
            </svg>
          )}
        </Show>
      </HoverAnchor>
    )}>
      <Show when={w()} fallback={
        <p class="p-3 text-xs">No context reading for this model in this chat yet. It appears once the agent reports one.</p>
      }>
        {(w) => <ContextCard value={w()} lastKnown={old()} />}
      </Show>
    </HoverPopover>
  );
}
