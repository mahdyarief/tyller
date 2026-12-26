import { ago } from "@/features/github/lib/words";
import {
  type AuditEntry,
  commandLabel,
  groupActivity,
} from "@/features/settings/remoteActivityModel";
import { SettingGroup, SettingRow } from "@/features/settings/SettingsForm";
import { Icon } from "@/ui/icon";
import { Clock01Icon } from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";

export function RemoteActivity(props: { entries?: AuditEntry[] | null }) {
  const groups = createMemo(() => groupActivity(props.entries ?? []));
  const [now, setNow] = createSignal(Date.now());
  const timer = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(timer));

  return (
    <SettingGroup title="Recent remote commands">
      <Show
        when={groups().length}
        fallback={
          <p class="flex items-center gap-2 px-3 py-3 text-xs text-muted-foreground">
            <Icon icon={Clock01Icon} size={14} strokeWidth={1.75} />
            {props.entries === undefined
              ? "Loading remote commands…"
              : props.entries === null
                ? "Could not load remote commands."
                : "No remote commands yet."}
          </p>
        }
      >
        <ul class="max-h-80 divide-y divide-border/60 overflow-y-auto">
          <For each={groups()}>
            {(entry) => {
              const date = new Date(entry.timestampMs);
              const iso = date.toISOString();
              return (
                <li>
                  <SettingRow
                    label={
                      <span class="flex flex-wrap items-center gap-x-2">
                        <span class="min-w-0 wrap-anywhere" title={entry.cmd}>
                          {commandLabel(entry.cmd)}
                        </span>
                        <Show when={entry.count > 1}>
                          <span class="text-muted-foreground tabular-nums">
                            ×{entry.count}
                          </span>
                        </Show>
                      </span>
                    }
                    description={
                      <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
                        <span class="min-w-0 wrap-anywhere">
                          {entry.deviceName}
                        </span>
                        <span class="shrink-0 rounded border border-border/60 px-1 text-[10px] whitespace-nowrap">
                          {entry.class}
                        </span>
                      </span>
                    }
                  >
                    <time
                      class="text-[11px] whitespace-nowrap text-muted-foreground tabular-nums"
                      datetime={iso}
                      title={date.toLocaleString()}
                    >
                      {ago(iso, now()).replace(/minutes?/, "min")}
                    </time>
                  </SettingRow>
                </li>
              );
            }}
          </For>
        </ul>
      </Show>
    </SettingGroup>
  );
}
