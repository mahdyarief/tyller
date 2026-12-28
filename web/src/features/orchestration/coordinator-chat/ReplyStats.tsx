import type { ChatItem_Serialize } from "@/core/bindings";
import { compactFormat } from "@/features/agents/usage/usageDisplay";
import { Tooltip } from "@/ui/tooltip";
import { createSignal, type Element } from "solid-js";
import type { HistoryEntry } from "./history";

const count = (n: number) => n.toLocaleString("en");
const took = (ms: number) => {
  const s = Math.round(ms / 1000);
  if (s < 60) return ms < 1000 ? "<1s" : `${s}s`;
  return s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor(s / 60) % 60}m`;
};

export function replyStats(row: HistoryEntry) {
  let since: number | undefined;
  let ms = 0;
  let usage: Extract<ChatItem_Serialize, { kind: "turn" }>["stats"];
  for (const { item, timestampMs } of row.events) {
    if (item.kind !== "turn") continue;
    if (item.state === "running") {
      // A restart marker is dated at recovery, not when the process died.
      if (item.reason === "continuing") {
        ms = 0;
        since = undefined;
      }
      since ??= timestampMs;
    } else if (since != null) {
      if (timestampMs < since) return;
      ms += timestampMs - since;
      since = undefined;
    }
    usage = item.stats;
  }
  if (!["completed", "failed", "cancelled"].includes(row.state ?? "")) return;
  const duration = ms > 0 && took(ms);
  const output = usage?.output || undefined;
  if (!duration && !output) return;
  // Replies saved before totals existed only know what was generated.
  const total = usage?.total || undefined;
  const tokens = total ? compactFormat.format(total) + " tokens" : output && compactFormat.format(output) + " output";
  const input = total && output ? total - output : usage?.input;
  // Provider timers can cover concurrent requests. Never include a review
  // pause if the reported time exceeds the known running intervals.
  const modelMs = ms && usage?.modelMs != null && usage.modelMs > ms ? undefined : usage?.modelMs;
  const elapsed = modelMs ?? ms;
  const speed = output && elapsed >= 1000 && (!ms || ms >= 1000)
    && (Math.round(output * 1000 / elapsed) || "<1") + " tok/s";
  const label = [
    row.continued && "Since continuation",
    duration,
    total && count(total) + " total tokens",
    input && count(input) + " input",
    usage?.cached && count(usage.cached) + " cached input",
    output && count(output) + " output",
    speed && speed + (modelMs == null ? " including tools" : " during generation"),
  ].filter(Boolean).join(" · ");
  return { duration, tokens, speed, label };
}

export function DetailTooltip(props: { label: string; children: Element; ring?: boolean }) {
  const [open, setOpen] = createSignal(false);
  let tappedOpen = false;
  return (
    <Tooltip label={props.label} open={open()} onOpenChange={setOpen}>
      {(Trigger) => (
        <Trigger
          class={props.ring ? "relative hit-area [--hit-width:32px] grid size-6 shrink-0 place-items-center text-koma-dim" : "relative hit-area text-xs text-koma-dim"}
          onPointerDown={() => { tappedOpen = open(); }}
          aria-label={props.label}
          onClick={() => {
            // Kobalte dismisses on click. Reopen after tap for touch screens.
            const next = !tappedOpen;
            tappedOpen = false;
            queueMicrotask(() => setOpen(next));
          }}
        >
          {props.children}
        </Trigger>
      )}
    </Tooltip>
  );
}

export function ReplyStats(props: { value: NonNullable<ReturnType<typeof replyStats>> }) {
  return (
    <DetailTooltip label={props.value.label}>
      {props.value.duration && "· " + props.value.duration}
      {props.value.tokens && <span class={props.value.duration ? "hidden @min-[440px]:inline" : ""}> · {props.value.tokens}</span>}
      {props.value.speed && <span class="hidden @min-[540px]:inline"> · {props.value.speed}</span>}
    </DetailTooltip>
  );
}
