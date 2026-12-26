import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Icon } from "@/ui/icon";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, Show } from "solid-js";
import { providerName, formatMoney, plural, formatCount, compactFormat } from "./usageDisplay";
import type { UsageSnapshot } from "./usageDisplay";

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
export function choicesOf(rows: Row[]) {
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

export function same(a: unknown, b: unknown) {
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

export function emptySum(): Sum {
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

export function add(sum: Sum, row: Row) {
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
export function costLabel(sum: Sum) {
  const parts: string[] = [];
  if (sum.cost != null) parts.push(formatMoney(sum.cost));
  if (sum.estimate != null)
    parts.push(`~${formatMoney(sum.estimate)}`.replace("~<", "<"));
  return parts.join(" + ") || "No price";
}

export function costNote(sum: Sum) {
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
export function sessionsOf(rows: Row[], order: string[]) {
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

export function Split(props: { sum: Sum }) {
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

export function SessionRow(props: { name: string; session: Session }) {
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

export function listed(labels: Map<string, string>) {
  return [...labels];
}

function sameRow(a: Row, b: Row) {
  return (Object.keys(b) as (keyof Row)[]).every((key) => a[key] === b[key]);
}

/** Keeps what did not change, so a quiet poll recounts and redraws nothing. */
export function merged(old: UsageSnapshot | undefined, next: UsageSnapshot) {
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
