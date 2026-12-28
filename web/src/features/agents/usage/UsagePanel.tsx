import { Select } from "@/ui/select";
import { For, Show } from "solid-js";
import { button, formatDateTime, partialLabel, providerName, authLabel, windowLabel, formatPercent, quotaAsOf, quotaSentence, chosenButton, field, plural } from "./usageDisplay";
import type { UsageSource, UsageRequest } from "./usageSource";
import { createUsagePanel } from "./usagePanelState";
import { costLabel, costNote, Split, SessionRow } from "./UsageSessions";

function Filter(props: {
  label: string;
  all: string;
  value: string;
  choices: Map<string, string>;
  onChange: (value: string) => void;
}) {
  return (
    <Show when={props.choices.size > 1}>
      <div class="flex min-w-0 flex-1 basis-32">
        <Select
          label={props.label}
          class="min-w-0 flex-1"
          value={props.value}
          options={[
            { value: "", label: props.all },
            ...[...props.choices].map(([value, label]) => ({ value, label })),
          ]}
          onChange={props.onChange}
        />
      </div>
    </Show>
  );
}

export type UsagePanelProps = {
  spaceId: string;
  remote: boolean;
  close: () => void;
  request: UsageRequest;
  source?: UsageSource;
};

export default function UsagePanel(props: UsagePanelProps) {
  const usageState: ReturnType<typeof createUsagePanel> = createUsagePanel(props);
  const { busy, denied, act, error, snapshot, quotaReset, range, setRange, customFrom, setCustomFrom, customTo, setCustomTo, chosen, provider, choices, setProvider, model, setModel, session, setSession, worker, setWorker, filtered, sessions, totals, canCollect, confirmClear, setConfirmClear } = usageState;

  return (
    <aside
      aria-label="Usage"
      aria-busy={busy() ? "true" : "false"}
      class="flex h-full w-full min-w-0 flex-col gap-3 overflow-auto bg-koma-panel p-3 text-xs text-koma-fg"
    >
      <header class="flex items-center gap-2">
        <h2 class="min-w-0 flex-1 truncate text-sm font-semibold">Usage</h2>
        <Show when={!props.remote}>
          <span class="border border-koma-border px-1.5 py-0.5 text-koma-dim">
            Workspace {props.spaceId}
          </span>
        </Show>
        <button
          data-slot="button"
          type="button"
          class={button}
          disabled={!!busy() || denied()}
          onClick={() => void act("refresh")}
        >
          Refresh
        </button>
        <button
          data-slot="button"
          type="button"
          class={button}
          aria-label="Close usage panel"
          onClick={() => props.close()}
        >
          Close
        </button>
      </header>

      <p class="text-koma-dim">
        Quotas come from each provider's own login; recorded spend belongs to
        this workspace.
      </p>

      <Show when={error()}>
        <p role="alert" class="border border-destructive p-2 text-destructive">
          {error()}
        </p>
      </Show>

      <Show when={denied()}>
        <section
          role="alert"
          data-state="denied"
          class="flex flex-col gap-1 border border-koma-border p-2"
        >
          <strong>Access denied</strong>
          <p>
            Reading workspace usage and account quotas is denied by default.
            Nothing is read until permission is granted on the host desktop.
          </p>
        </section>
      </Show>

      <Show
        when={snapshot()}
        fallback={
          <Show when={!denied()}>
            <p class="text-koma-dim">
              {busy() === "read" ? "Loading usage…" : "No usage data."}
            </p>
          </Show>
        }
      >
        {(snap) => (
          <>
            <div class="space-y-1 text-koma-dim">
              <p>Updated {formatDateTime(snap().updatedAt)}</p>
              <Show when={snap().partial}>
                <p class="border border-koma-border px-1.5 py-0.5">
                  {partialLabel(snap().missing)}
                </p>
              </Show>
            </div>

            <section
              aria-label="CLI clients"
              class="flex flex-col gap-2 border-t border-koma-border pt-2"
            >
              <Show
                when={snap().clients.length > 0}
                fallback={<p class="text-koma-dim">No CLI clients detected.</p>}
              >
                <For each={snap().clients}>
                  {(client) => (
                    <div class="min-w-0 space-y-1 border border-koma-border p-2">
                      <div class="flex min-w-0 items-center gap-x-2 whitespace-nowrap">
                        <strong class="min-w-0 flex-1 truncate">
                          {providerName(client.provider)}
                        </strong>
                        <Show
                          when={client.installed}
                          fallback={<span class="shrink-0">Not installed</span>}
                        >
                          <span class="min-w-0 truncate">
                            {client.version ??
                              (client.inventoryPending
                                ? "Reading version…"
                                : "Version unavailable")}
                          </span>
                          <Show
                            when={authLabel(
                              client.auth,
                              client.quotas.length > 0,
                            )}
                          >
                            <span class="min-w-0 truncate">
                              {authLabel(client.auth, client.quotas.length > 0)}
                            </span>
                          </Show>
                        </Show>
                      </div>
                      <Show when={client.installed}>
                        <For each={client.quotas}>
                          {(quota) => {
                            const used = Math.min(
                              100,
                              Math.max(
                                0,
                                Number.isFinite(quota.usedPercent)
                                  ? quota.usedPercent
                                  : 0,
                              ),
                            );
                            return (
                              <div>
                                <div class="flex items-center gap-2">
                                  <span class="min-w-0 truncate">
                                    {windowLabel(quota)}
                                  </span>
                                  <div
                                    class="h-1.5 min-w-16 flex-1 basis-16 bg-koma-border"
                                    role="presentation"
                                  >
                                    <div
                                      class="h-full bg-koma-accent"
                                      style={{ width: `${used}%` }}
                                    />
                                  </div>
                                  <span class="shrink-0 tabular-nums">
                                    {formatPercent(used)}% used
                                  </span>
                                </div>
                                <p class="text-koma-dim">{quotaReset(quota)}</p>
                              </div>
                            );
                          }}
                        </For>
                        <Show when={client.quotas.length > 0}>
                          <p class="text-koma-dim">
                            {usageState.stale() || client.quotaNote ? "Old reading, " : ""}as of {formatDateTime(quotaAsOf(client.quotas))}
                          </p>
                        </Show>
                        <Show when={client.quotaNote?.trim()}>
                          <p class="text-koma-dim">{client.quotaNote}</p>
                        </Show>
                        <Show
                          when={
                            client.quotaPending && client.quotas.length === 0
                          }
                        >
                          <p class="text-koma-dim">Reading quota…</p>
                        </Show>
                        <Show
                          when={
                            !client.quotaPending &&
                            !client.quotaNote?.trim() &&
                            client.quotas.length === 0
                          }
                        >
                          <p class="text-koma-dim">{quotaSentence(client)}</p>
                        </Show>
                      </Show>
                    </div>
                  )}
                </For>
              </Show>
            </section>

            <section
              aria-label="Filters"
              class="flex flex-col gap-2 border-t border-koma-border pt-2"
            >
              <div
                class="flex flex-wrap items-center gap-1"
                role="group"
                aria-label="Date range"
              >
                <For
                  each={
                    [
                      ["day", "Day"],
                      ["week", "Week"],
                      ["month", "Month"],
                      ["custom", "Custom"],
                    ] as const
                  }
                >
                  {([value, label]) => (
                    <button
                      data-slot="button"
                      type="button"
                      class={range() === value ? chosenButton : button}
                      aria-pressed={range() === value ? "true" : "false"}
                      onClick={() => setRange(value)}
                    >
                      {label}
                    </button>
                  )}
                </For>
                <span class="text-koma-dim">Local time</span>
              </div>
              <Show when={range() === "custom"}>
                <div class="flex flex-wrap items-center gap-2">
                  <label class="flex items-center gap-1">
                    From
                    <input
                      type="date"
                      aria-label="From date"
                      class={field}
                      value={customFrom()}
                      onChange={(e) => setCustomFrom(e.currentTarget.value)}
                    />
                  </label>
                  <label class="flex items-center gap-1">
                    To
                    <input
                      type="date"
                      aria-label="To date"
                      class={field}
                      value={customTo()}
                      onChange={(e) => setCustomTo(e.currentTarget.value)}
                    />
                  </label>
                </div>
              </Show>
              <div class="flex flex-wrap gap-2">
                <Filter
                  label="Provider"
                  all="All providers"
                  value={chosen(provider(), choices().providers)}
                  choices={choices().providers}
                  onChange={setProvider}
                />
                <Filter
                  label="Model"
                  all="All models"
                  value={chosen(model(), choices().models)}
                  choices={choices().models}
                  onChange={setModel}
                />
                <Filter
                  label="Session"
                  all="All sessions"
                  value={chosen(session(), choices().sessions)}
                  choices={choices().sessions}
                  onChange={setSession}
                />
                <Filter
                  label="Worker"
                  all="All workers"
                  value={chosen(worker(), choices().workers)}
                  choices={choices().workers}
                  onChange={setWorker}
                />
              </div>
            </section>

            <section
              aria-label="Recorded spend"
              class="flex flex-col gap-2 border-t border-koma-border pt-2"
            >
              <div class="flex items-center gap-2">
                <strong class="min-w-0 flex-1">Recorded spend</strong>
                <Show when={filtered().length > 0}>
                  <span class="shrink-0 text-koma-dim">
                    {plural(sessions().length, "session")} ·{" "}
                    {plural(filtered().length, "message")}
                  </span>
                </Show>
              </div>
              <Show
                when={filtered().length > 0}
                fallback={<p class="text-koma-dim">No usage in this range.</p>}
              >
                <div class="space-y-1" role="group" aria-label="Total">
                  <p>
                    <strong class="text-sm tabular-nums">
                      {costLabel(totals())}
                    </strong>{" "}
                    <span class="text-koma-dim">{costNote(totals())}</span>
                  </p>
                  <Split sum={totals()} />
                </div>
                <ul
                  aria-label="Sessions"
                  class="divide-y divide-koma-border border-y border-koma-border"
                >
                  <For each={sessions()} keyed={(entry) => entry.id}>
                    {(entry) => (
                      <SessionRow
                        name={choices().sessions.get(entry().id) ?? ""}
                        session={entry()}
                      />
                    )}
                  </For>
                </ul>
              </Show>
              <div class="flex flex-wrap items-center gap-2 border-t border-koma-border pt-2">
                <Show
                  when={canCollect()}
                  fallback={
                    <span class="text-koma-dim">
                      Changing recording needs full access.
                    </span>
                  }
                >
                  <Show when={!confirmClear()}>
                    <button
                      data-slot="button"
                      type="button"
                      class={button}
                      disabled={!!busy()}
                      onClick={() =>
                        void act(snap().enabled ? "disable" : "enable")
                      }
                    >
                      {snap().enabled ? "Stop recording" : "Start recording"}
                    </button>
                    <button
                      data-slot="button"
                      type="button"
                      class={button}
                      disabled={!!busy()}
                      onClick={() => setConfirmClear(true)}
                    >
                      Clear history
                    </button>
                  </Show>
                </Show>
              </div>
              <Show when={confirmClear() && canCollect()}>
                <div
                  role="group"
                  aria-label="Confirm clear history"
                  class="flex flex-col gap-2 border border-koma-border p-2"
                >
                  <span>
                    Clear all local usage history for this workspace? This
                    cannot be undone.
                  </span>
                  <div class="flex flex-wrap gap-2">
                    <button
                      data-slot="button"
                      type="button"
                      class={button}
                      disabled={!!busy()}
                      onClick={() => void act("clear")}
                    >
                      Confirm clear
                    </button>
                    <button
                      data-slot="button"
                      type="button"
                      class={button}
                      onClick={() => setConfirmClear(false)}
                    >
                      Cancel
                    </button>
                  </div>
                </div>
              </Show>
            </section>
          </>
        )}
      </Show>
    </aside>
  );
}

export type { UsageSnapshot } from "./usageDisplay";
