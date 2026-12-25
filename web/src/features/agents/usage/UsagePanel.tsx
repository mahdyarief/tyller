import { errorMessage } from "@/core/errorMessage";
import { hasFullAccess } from "@/core/remoteWorkspace";
import { cn } from "@/core/utils";
import { AgentGlyph } from "@/features/tabs/tabPresentation";
import { Icon } from "@/ui/Icon";
import { Select } from "@/ui/select";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";

export type UsageSnapshot = {
  enabled: boolean;
  partial: boolean;
  missing?: string[];
  updatedAt: number;
  clients: {
    provider: string;
    installed: boolean;
    version: string | null;
    auth: string;
    quotas: {
      windowMinutes: number;
      usedPercent: number;
      resetsAt: number | null;
      at: number;
      label?: string | null;
    }[];
    quotaNote?: string | null;
    quotaPending?: boolean;
    inventoryPending?: boolean;
  }[];
  rows: {
    at: number;
    provider: string;
    session: string;
    worker: string | null;
    workerName?: string | null;
    model: string;
    input: number;
    output: number;
    cacheRead: number;
    cacheWrite: number;
    costMicros: number | null;
    estimatedCostMicros?: number | null;
    rateVersion?: string | null;
  }[];
};

/** `follow` answers with the recorded rows only, without clients or quotas. */
type Action = "read" | "follow" | "refresh" | "enable" | "disable" | "clear";
type Range = "day" | "week" | "month" | "custom";

const button =
  "inline-flex h-7 shrink-0 items-center justify-center rounded-md border border-koma-border bg-koma-bg px-2 text-xs text-koma-fg transition-colors hover:bg-koma-hover disabled:cursor-not-allowed disabled:opacity-50 focus-visible:outline focus-visible:outline-1 focus-visible:outline-koma-accent";
const chosenButton = cn(
  button,
  "border-primary bg-primary text-primary-foreground hover:bg-primary",
);
const field =
  "min-w-0 border border-koma-border bg-koma-bg px-1.5 py-1 text-xs text-koma-fg";

const countFormat = new Intl.NumberFormat("en-US");
const percentFormat = new Intl.NumberFormat("en-US", {
  maximumFractionDigits: 1,
});
const usdFormat = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
});
const compactFormat = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});
const dateTimeFormat = new Intl.DateTimeFormat(undefined, {
  dateStyle: "medium",
  timeStyle: "short",
});

function formatCount(value: number) {
  return countFormat.format(value);
}

function formatMoney(micros: number) {
  return micros > 0 && micros < 10_000
    ? "<$0.01"
    : usdFormat.format(micros / 1_000_000);
}

function plural(count: number, word: string) {
  return `${formatCount(count)} ${word}${count === 1 ? "" : "s"}`;
}

function formatPercent(value: number) {
  return percentFormat.format(value);
}

function formatDateTime(ms: number) {
  return dateTimeFormat.format(ms);
}

function formatWindow(minutes: number) {
  if (minutes > 0 && minutes % 1440 === 0) return `${minutes / 1440}d`;
  if (minutes > 0 && minutes % 60 === 0) return `${minutes / 60}h`;
  return `${minutes}m`;
}

function authLabel(auth: string, hasQuota: boolean) {
  if (hasQuota) return "Signed in";
  const value = auth.trim().toLowerCase();
  if (value === "authenticated") return "Signed in";
  if (value === "notauthenticated") return "Not signed in";
  return "";
}

function providerName(provider: string) {
  const id = provider.trim().toLowerCase();
  if (id === "claude") return "Claude";
  if (id === "codex") return "Codex";
  if (id === "agy") return "agy";
  return provider;
}

function windowLabel(quota: { windowMinutes: number; label?: string | null }) {
  const base = `${formatWindow(quota.windowMinutes)} window`;
  const label = quota.label?.trim();
  return label ? `${base} · ${label}` : base;
}

function quotaSentence(client: {
  provider: string;
  quotaNote?: string | null;
}) {
  const note = client.quotaNote?.trim();
  if (note) return note;
  return "No quota reported yet.";
}

function quotaAsOf(quotas: { at: number }[]) {
  return Math.max(...quotas.map((quota) => quota.at));
}

const MISSING: Record<string, string> = {
  pruned: "oldest records removed",
  skipped: "part of a log could not be read",
  past: "use before a session was first seen",
  reading: "still reading logs",
};

function partialLabel(missing: string[] = []) {
  const reasons = missing.flatMap((reason) => MISSING[reason] ?? []);
  return ["Partial data", reasons.join(", ")].filter(Boolean).join(": ");
}

const POLL_MS = 1000;
const FOLLOW_MS = 5000;
const REFRESH_MS = 15 * 60 * 1000;

function pageVisible() {
  return (
    typeof document === "undefined" || document.visibilityState !== "hidden"
  );
}

function isDenied(error: unknown) {
  const code =
    error &&
    typeof error === "object" &&
    typeof (error as { code?: unknown }).code === "string"
      ? (error as { code: string }).code
      : "";
  const name = error instanceof Error ? error.name : "";
  const text = `${name} ${code} ${errorMessage(error)}`;
  return /\b(denied|forbidden|permission|unauthori[sz]ed|not allowed)\b/i.test(
    text,
  );
}

function pad(value: number) {
  return String(value).padStart(2, "0");
}

function localDateInput(ms: number) {
  const date = new Date(ms);
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

function parseDateInput(value: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!match) return null;
  const date = new Date(
    Number(match[1]),
    Number(match[2]) - 1,
    Number(match[3]),
  );
  return Number.isNaN(date.getTime()) ? null : date.getTime();
}

function addLocalDays(ms: number, days: number) {
  const date = new Date(ms);
  return new Date(
    date.getFullYear(),
    date.getMonth(),
    date.getDate() + days,
  ).getTime();
}

type Row = UsageSnapshot["rows"][number];

const startFormat = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});

/** A label per id, in the order given; a repeated label gets a number. */
function numbered(entries: Iterable<[string, string]>) {
  const used = new Map<string, number>();
  const labels = new Map<string, string>();
  for (const [id, label] of entries) {
    const count = (used.get(label) ?? 0) + 1;
    used.set(label, count);
    labels.set(id, count > 1 ? `${label} (${count})` : label);
  }
  return labels;
}

function workerLabel(row: Row) {
  return row.workerName || `Worker ${row.worker?.slice(-6)}`;
}

/** Labels of the values rows can be filtered by, oldest first. */
function choicesOf(rows: Row[]) {
  const providers = new Map<string, string>();
  const models = new Map<string, string>();
  const sessions = new Map<string, string>();
  const workers = new Map<string, string>();
  for (const row of [...rows].sort((a, b) => a.at - b.at)) {
    providers.set(row.provider, providerName(row.provider));
    if (row.model) models.set(row.model, row.model);
    if (row.worker != null) workers.set(row.worker, workerLabel(row));
    if (!sessions.has(row.session)) {
      const who =
        row.worker == null ? providerName(row.provider) : workerLabel(row);
      // The time stays whole when a long name wraps.
      const start = startFormat.format(row.at).replace(/\s(?=\S+$)/, "\u00a0");
      sessions.set(row.session, `${who} · ${start}`);
    }
  }
  return {
    providers,
    models,
    sessions: numbered(sessions),
    workers: numbered(workers),
  };
}

function same(a: unknown, b: unknown) {
  return JSON.stringify(a) === JSON.stringify(b);
}

type Sum = {
  count: number;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  /** Null when no message has one. */
  cost: number | null;
  estimate: number | null;
  unpriced: number;
  rates: Set<string>;
};

function emptySum(): Sum {
  return {
    count: 0,
    input: 0,
    output: 0,
    cacheRead: 0,
    cacheWrite: 0,
    cost: null,
    estimate: null,
    unpriced: 0,
    rates: new Set(),
  };
}

function add(sum: Sum, row: Row) {
  sum.count++;
  sum.input += row.input;
  sum.output += row.output;
  sum.cacheRead += row.cacheRead;
  sum.cacheWrite += row.cacheWrite;
  if (row.costMicros != null) {
    sum.cost = (sum.cost ?? 0) + row.costMicros;
  } else if (row.estimatedCostMicros != null) {
    sum.estimate = (sum.estimate ?? 0) + row.estimatedCostMicros;
    if (row.rateVersion) sum.rates.add(row.rateVersion);
  } else sum.unpriced++;
}

/** An estimate carries "~", so it never reads as a billed amount. */
function costLabel(sum: Sum) {
  const parts: string[] = [];
  if (sum.cost != null) parts.push(formatMoney(sum.cost));
  if (sum.estimate != null)
    parts.push(`~${formatMoney(sum.estimate)}`.replace("~<", "<"));
  return parts.join(" + ") || "No price";
}

function costNote(sum: Sum) {
  const parts: string[] = [];
  if (sum.estimate != null) {
    parts.push("estimated, not billed");
    if (sum.rates.size > 0)
      parts.push(`rate ${sum.rates.size > 1 ? "mixed" : [...sum.rates][0]}`);
  }
  if (sum.unpriced > 0)
    parts.push(`${plural(sum.unpriced, "message")} without a price`);
  return parts.join(" · ");
}

type Session = {
  id: string;
  provider: string;
  sum: Sum;
  models: Map<string, Sum>;
};

/** One entry per session, in the order given. */
function sessionsOf(rows: Row[], order: string[]) {
  const sessions = new Map<string, Session>();
  for (const row of rows) {
    let session = sessions.get(row.session);
    if (!session) {
      session = {
        id: row.session,
        provider: row.provider,
        sum: emptySum(),
        models: new Map(),
      };
      sessions.set(row.session, session);
    }
    let model = session.models.get(row.model);
    if (!model) {
      model = emptySum();
      session.models.set(row.model, model);
    }
    add(session.sum, row);
    add(model, row);
  }
  return order.flatMap((id) => sessions.get(id) ?? []);
}

function modelLabel(model: string) {
  return model || "Unknown model";
}

/** Short enough for a phone; the unfolded row has the full names. */
function modelsLabel(models: Map<string, Sum>) {
  const [first, ...more] = [...models]
    .sort((a, b) => b[1].output - a[1].output)
    .map(([model]) => model);
  const name = modelLabel(first).replace(/^claude-/, "");
  return more.length > 0 ? `${name} +${more.length}` : name;
}

function Split(props: { sum: Sum }) {
  return (
    <p class="tabular-nums text-koma-dim">
      <For
        each={[
          `In: ${formatCount(props.sum.input)}`,
          `Out: ${formatCount(props.sum.output)}`,
          `Cache read: ${formatCount(props.sum.cacheRead)}`,
          `Cache write: ${formatCount(props.sum.cacheWrite)}`,
        ]}
        keyed={false}
      >
        {(part) => <span class="mr-3 inline-block">{part()} </span>}
      </For>
    </p>
  );
}

function SessionRow(props: { name: string; session: Session }) {
  const [open, setOpen] = createSignal(false);
  const sum = () => props.session.sum;
  const tokens = () =>
    sum().input + sum().output + sum().cacheRead + sum().cacheWrite;
  const models = createMemo(() =>
    [...props.session.models].sort((a, b) => b[1].output - a[1].output),
  );
  return (
    <li>
      <details onToggle={(e) => setOpen(e.currentTarget.open)}>
        {/* The shared touch area would reach into the next row. */}
        <summary class="block cursor-pointer list-none rounded-sm outline-none after:hidden! hover:bg-koma-hover focus-visible:outline focus-visible:outline-1 focus-visible:outline-koma-accent [&::-webkit-details-marker]:hidden">
          <span class="flex items-start gap-2">
            <span class="flex h-4 items-center">
              <AgentGlyph
                agent={
                  props.session.provider === "agy"
                    ? "antigravity"
                    : props.session.provider
                }
                size={14}
              />
            </span>
            <span class="min-w-0 flex-1 wrap-anywhere">{props.name}</span>
            <span class="max-w-28 truncate text-koma-dim">
              {modelsLabel(props.session.models)}
            </span>
            <span class="shrink-0 tabular-nums">{costLabel(sum())}</span>
          </span>
          <span class="flex items-center gap-2 pl-[22px] text-koma-dim">
            <span class="min-w-0 flex-1 tabular-nums">
              {compactFormat.format(tokens())} tokens ·{" "}
              {plural(sum().count, "message")}
            </span>
            <Icon
              icon={ArrowDown01Icon}
              size={12}
              strokeWidth={2}
              class={["shrink-0", open() && "rotate-180"]}
            />
          </span>
        </summary>
        <Show when={open()}>
          <div class="space-y-1 pt-0! pb-2 pl-[22px]">
            <Show when={models().length > 1}>
              <Split sum={sum()} />
            </Show>
            <Show when={sum().unpriced > 0}>
              <p class="text-koma-dim">
                {plural(sum().unpriced, "message")} without a price
              </p>
            </Show>
            <For each={models()} keyed={(entry) => entry[0]}>
              {(entry) => (
                <div>
                  <div class="flex gap-2">
                    <span class="min-w-0 flex-1 wrap-anywhere">
                      {modelLabel(entry()[0])}
                    </span>
                    <span class="shrink-0 tabular-nums">
                      {costLabel(entry()[1])}
                    </span>
                  </div>
                  <Split sum={entry()[1]} />
                </div>
              )}
            </For>
          </div>
        </Show>
      </details>
    </li>
  );
}

function listed(labels: Map<string, string>) {
  return [...labels];
}

function sameRow(a: Row, b: Row) {
  return (Object.keys(b) as (keyof Row)[]).every((key) => a[key] === b[key]);
}

/** Keeps what did not change, so a quiet poll recounts and redraws nothing. */
function merged(old: UsageSnapshot | undefined, next: UsageSnapshot) {
  if (!old) return next;
  const quiet =
    old.rows.length === next.rows.length &&
    next.rows.every((row, i) => sameRow(old.rows[i], row));
  return {
    ...next,
    clients: same(old.clients, next.clients) ? old.clients : next.clients,
    rows: quiet ? old.rows : next.rows,
  };
}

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
  request: (spaceId: string, action: Action) => Promise<UsageSnapshot>;
};
export default function UsagePanel(props: UsagePanelProps) {
  const canCollect = () => !props.remote || hasFullAccess();
  const [snapshot, setSnapshot] = createSignal<UsageSnapshot>();
  const [busy, setBusy] = createSignal<Action | null>(null);
  const [error, setError] = createSignal("");
  const [denied, setDenied] = createSignal(false);
  const [range, setRange] = createSignal<Range>("day");
  const initialDay = localDateInput(Date.now());
  const [customFrom, setCustomFrom] = createSignal(initialDay);
  const [customTo, setCustomTo] = createSignal(initialDay);
  const [provider, setProvider] = createSignal("");
  const [model, setModel] = createSignal("");
  const [session, setSession] = createSignal("");
  const [worker, setWorker] = createSignal("");
  const [confirmClear, setConfirmClear] = createSignal(false);

  let generation = 0;
  let mounted = true;
  let pollTimer: ReturnType<typeof setTimeout> | undefined;
  let quiet = false;
  let readDue = false;

  function clearPoll() {
    if (pollTimer !== undefined) {
      clearTimeout(pollTimer);
      pollTimer = undefined;
    }
  }

  function hasPending() {
    return (
      snapshot()?.clients.some(
        (client) => client.quotaPending || client.inventoryPending,
      ) ?? false
    );
  }

  function pendingIn(known: UsageSnapshot) {
    return known.clients.some(
      (client) => client.quotaPending || client.inventoryPending,
    );
  }

  function schedulePoll(known?: UsageSnapshot) {
    clearPoll();
    const pending = known ? pendingIn(known) : hasPending();
    const recording = (known ?? snapshot())?.enabled;
    if (!mounted || !pageVisible() || !(pending || recording)) return;
    pollTimer = setTimeout(
      () => {
        pollTimer = undefined;
        void quietLoad(pending || readDue ? "read" : "follow");
      },
      pending ? POLL_MS : FOLLOW_MS,
    );
  }

  async function quietLoad(action: "read" | "follow") {
    if (!mounted || denied()) return;
    if (quiet) {
      readDue ||= action === "read";
      return;
    }
    if (busy()) {
      schedulePoll();
      return;
    }
    const id = generation;
    quiet = true;
    clearPoll();
    if (action === "read") readDue = false;
    let nextSnapshot: UsageSnapshot | undefined;
    let stop = false;
    try {
      const next = await props.request(props.spaceId, action);
      if (id !== generation || !mounted) return;
      const old = snapshot();
      if (action === "follow" && old) next.clients = old.clients;
      nextSnapshot = next;
      setSnapshot(merged(old, next));
      setError("");
    } catch (caught) {
      if (id !== generation || !mounted) return;
      if (isDenied(caught)) {
        stop = true;
        setSnapshot(undefined);
        setDenied(true);
        setError("");
      }
    } finally {
      quiet = false;
      if (!mounted) {
        clearPoll();
      } else if (stop) {
        clearPoll();
      } else if (id === generation) {
        schedulePoll(nextSnapshot);
      }
    }
  }

  async function load(spaceId: string, action: Action) {
    const id = ++generation;
    clearPoll();
    setBusy(action);
    try {
      const next = await props.request(spaceId, action);
      if (id !== generation || !mounted) return;
      setSnapshot(merged(snapshot(), next));
      setDenied(false);
      setError("");
      schedulePoll(next);
    } catch (caught) {
      if (id !== generation || !mounted) return;
      clearPoll();
      if (isDenied(caught)) {
        setSnapshot(undefined);
        setDenied(true);
        setError("");
      } else {
        setError(errorMessage(caught));
      }
    } finally {
      if (id === generation) setBusy(null);
    }
  }

  const onVisibility = () => {
    if (!mounted) return;
    if (pageVisible()) void quietLoad("read");
    else clearPoll();
  };
  if (typeof document !== "undefined") {
    document.addEventListener("visibilitychange", onVisibility);
  }
  const refreshTimer = setInterval(() => {
    if (mounted && pageVisible() && !denied()) void quietLoad("read");
  }, REFRESH_MS);

  onCleanup(() => {
    generation++;
    mounted = false;
    clearPoll();
    clearInterval(refreshTimer);
    if (typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", onVisibility);
    }
  });

  createEffect(
    () => props.spaceId,
    (spaceId) => {
      setSnapshot(undefined);
      setError("");
      setDenied(false);
      setConfirmClear(false);
      setProvider("");
      setModel("");
      setSession("");
      setWorker("");
      void load(spaceId, "read");
    },
  );

  async function act(action: Action) {
    if (busy()) return;
    setConfirmClear(false);
    await load(props.spaceId, action);
  }

  const bounds = createMemo<[number, number]>(() => {
    const now = new Date();
    const year = now.getFullYear();
    const month = now.getMonth();
    const day = now.getDate();
    const startOfDay = new Date(year, month, day).getTime();
    if (range() === "day")
      return [startOfDay, new Date(year, month, day + 1).getTime()];
    if (range() === "week") {
      const offset = (now.getDay() + 6) % 7;
      return [
        new Date(year, month, day - offset).getTime(),
        new Date(year, month, day - offset + 7).getTime(),
      ];
    }
    if (range() === "month")
      return [
        new Date(year, month, 1).getTime(),
        new Date(year, month + 1, 1).getTime(),
      ];
    const from = parseDateInput(customFrom());
    const to = parseDateInput(customTo());
    const start = from ?? -Infinity;
    const end = to == null ? Infinity : addLocalDays(to, 1);
    return [start > end ? Infinity : start, end];
  });

  // Equal choices stay the same objects, so a poll leaves an open menu alone.
  const rows = createMemo(() => snapshot()?.rows ?? []);
  const choices = createMemo(() => choicesOf(rows()), {
    equals: (a, b) =>
      same(Object.values(a).map(listed), Object.values(b).map(listed)),
  });
  // A value that is gone, for example after clearing, filters nothing.
  const chosen = (value: string, known: Map<string, string>) =>
    known.has(value) ? value : "";

  const filtered = createMemo(() => {
    const [start, end] = bounds();
    const selectedProvider = chosen(provider(), choices().providers);
    const selectedModel = chosen(model(), choices().models);
    const selectedSession = chosen(session(), choices().sessions);
    const selectedWorker = chosen(worker(), choices().workers);
    return rows().filter(
      (row) =>
        row.at >= start &&
        row.at < end &&
        (!selectedProvider || row.provider === selectedProvider) &&
        (!selectedModel || row.model === selectedModel) &&
        (!selectedSession || row.session === selectedSession) &&
        (!selectedWorker || row.worker === selectedWorker),
    );
  });

  const totals = createMemo(() => {
    const sum = emptySum();
    for (const row of filtered()) add(sum, row);
    return sum;
  });
  // Newest start first: a running session never trades places with another.
  const sessions = createMemo(() =>
    sessionsOf(filtered(), [...choices().sessions.keys()].reverse()),
  );

  const quotaReset = (quota: {
    windowMinutes: number;
    usedPercent: number;
    resetsAt: number | null;
    at: number;
  }) => {
    if (quota.resetsAt == null) return "Reset time unavailable";
    if (
      !Number.isFinite(quota.resetsAt) ||
      quota.resetsAt > 8_640_000_000_000_000
    )
      return "Reset time unavailable";
    if (quota.resetsAt <= Date.now()) return "Reset time passed";
    return `Resets ${formatDateTime(quota.resetsAt)}`;
  };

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
                            as of {formatDateTime(quotaAsOf(client.quotas))}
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
