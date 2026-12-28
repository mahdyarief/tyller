import type { ChatAccess_Serialize, ChatSnapshot_Serialize, ContextCompaction, ContextWindow, TurnContext } from "@/core/bindings";
import { compactFormat } from "@/features/agents/usage/usageDisplay";
import { For, Show } from "solid-js";
import { DetailTooltip } from "./ReplyStats";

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

export function ContextRing(props: { value?: ContextWindow | null }) {
  return (
    <Show when={props.value}>
      {(w) => (
        <DetailTooltip ring label={`Context ${format(w().used)} / ${format(w().size)} · Last measured request`}>
          <svg aria-hidden="true" class="size-4" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2.5">
            <circle cx="10" cy="10" r="8" opacity=".25" />
            <circle cx="10" cy="10" r="8" pathLength="100" transform="rotate(-90 10 10)"
              stroke-dasharray={`${100 * w().used / w().size} 100`} />
          </svg>
        </DetailTooltip>
      )}
    </Show>
  );
}
