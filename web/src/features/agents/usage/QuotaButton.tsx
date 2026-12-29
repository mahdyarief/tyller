import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { createMemo, For, Show } from "solid-js";
import {
  formatDateTime,
  formatPercent,
  providerName,
  type UsageSnapshot,
} from "./usageDisplay";
import type { UsageSource } from "./usageSource";

type Clients = UsageSnapshot["clients"];

export function quotaEntries(clients: Clients, now: number, stale: boolean) {
  return ["agy", "claude", "codex", "commandcode"].flatMap((provider) => {
    const client = clients.find((c) => c.provider === provider);
    if (!client?.installed || client.auth.toLowerCase() === "notauthenticated")
      return [];
    const quota = client.quotas
      .filter(
        (q) =>
          Number.isFinite(q.usedPercent) &&
          (q.resetsAt == null || q.resetsAt > now),
      )
      .sort((a, b) => b.usedPercent - a.usedPercent)[0];
    if (!quota) return [];
    const used = Math.max(0, Math.min(100, quota.usedPercent));
    const old = stale || !!client.quotaNote;
    const model =
      provider === "claude" && quota.label === "Fable" ? "Fable" : "";
    const minutes = quota.windowMinutes;
    const duration =
      minutes % 1440 === 0
        ? `${minutes / 1440}-day`
        : minutes % 60 === 0
          ? `${minutes / 60}-hour`
          : `${minutes}-minute`;
    const reset =
      quota.resetsAt && quota.resetsAt <= 8_640_000_000_000_000
        ? `resets ${formatDateTime(quota.resetsAt)}`
        : "reset time unavailable";
    const window = [
      quota.label,
      quota.label?.includes(duration) ? "" : duration,
      "window",
    ]
      .filter(Boolean)
      .join(" ");
    const title = `${providerName(provider)}, ${window}, ${formatPercent(used)}% used, ${reset}${old ? ", old reading" : ""}`;
    return [{ provider, model, used, old, title, percent: quota.usedPercent }];
  });
}

export function QuotaButton(props: {
  source: UsageSource;
  expanded: boolean;
  toggle: () => void;
}) {
  const clients = createMemo(() => props.source.snapshot()?.clients);
  const entries = createMemo(() =>
    quotaEntries(clients() ?? [], props.source.now(), props.source.stale()),
  );
  const highest = createMemo(() =>
    entries().reduce((a, b) => (b.percent > a.percent ? b : a), entries()[0]),
  );
  const label = () => ["Usage", ...entries().map((e) => e.title)].join("\n");
  return (
    <button
      type="button"
      aria-expanded={props.expanded ? "true" : "false"}
      aria-label={label()}
      title={label()}
      onClick={props.toggle}
      class="inline-flex h-5 shrink-0 items-center gap-2 whitespace-nowrap rounded-md border border-koma-border bg-koma-bg px-1.5 text-[11px] tabular-nums text-koma-fg hover:bg-koma-hover focus-visible:outline focus-visible:outline-1 focus-visible:outline-koma-accent"
    >
      <Show when={entries().length} fallback="Usage">
        <span class="hidden text-koma-dim lg:inline">Used</span>
        <For each={entries()}>
          {(entry) => (
            <span
              class={`${entry === highest() ? "inline-flex" : "hidden md:inline-flex"} items-center gap-1`}
            >
              <AgentGlyph
                agent={
                  entry.provider === "agy" ? "antigravity" : entry.provider
                }
                size={13}
              />
              <span
                class={
                  entry.used >= 90
                    ? "font-semibold text-destructive"
                    : entry.used >= 80
                      ? "font-medium text-amber-600 dark:text-amber-400"
                      : "text-koma-dim"
                }
              >
                {formatPercent(entry.used)}%
              </span>
              <Show when={entry.model}>
                <span class="hidden lg:inline">{entry.model}</span>
              </Show>
              <Show when={entry.old}>
                <span class="text-koma-dim">old</span>
              </Show>
            </span>
          )}
        </For>
      </Show>
    </button>
  );
}
