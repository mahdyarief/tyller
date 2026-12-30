import { errorMessage } from "@/core/errorMessage";
import { cn } from "@/core/utils";

export type AccountState =
  | "unknown"
  | "signedOut"
  | "stale"
  | "throttled"
  | "exhausted"
  | "ok";

/** What is known of one login of an agent. */
export type Reading = {
  quotas: {
    windowMinutes: number;
    usedPercent: number;
    resetsAt: number | null;
    at: number;
    label?: string | null;
  }[];
  quotaNote?: string | null;
  quotaPending?: boolean;
  accountState?: AccountState;
  /** The plan as the provider names it. */
  plan?: string | null;
  /** When the provider was last asked. */
  observedAt?: number | null;
};

/** An account the person added beside the CLI's own login. */
export type Account = Reading & {
  account: string;
  label: string;
  /** The next start of this agent uses it. */
  selected: boolean;
  /** What to type in its terminal to sign in. */
  loginCommand: string;
};

export type Client = Reading & {
  provider: string;
  name?: string | null;
  installed: boolean;
  version: string | null;
  auth: string;
  inventoryPending?: boolean;
  /** Its own login: replaced and not read since, or just read with another plan. */
  defaultLogin?: "same" | "unchecked" | "changed";
  /** Absent when this agent cannot have added accounts here. */
  accounts?: Account[];
};

export type AccountChange =
  | { type: "add"; provider: string; label: string }
  | { type: "rename"; account: string; label: string }
  | { type: "select"; provider: string; account: string | null }
  | { type: "forget"; account: string }
  | { type: "signIn"; account: string };

export type UsageSnapshot = {
  enabled: boolean;
  partial: boolean;
  missing?: string[];
  updatedAt: number;
  clients: Client[];
  /** This page may add, choose, sign in and forget accounts. */
  canChangeAccounts?: boolean;
  /** The terminal a sign-in was opened in. */
  openedTab?: number;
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
export type Action =
  | "read"
  | "follow"
  | "refresh"
  | "enable"
  | "disable"
  | "clear"
  | "account";

export type Range = "day" | "week" | "month" | "custom";

export const button =
  "inline-flex h-7 shrink-0 items-center justify-center rounded-md border border-koma-border bg-koma-bg px-2 text-xs text-koma-fg transition-colors hover:bg-koma-hover disabled:cursor-not-allowed disabled:opacity-50 focus-visible:outline focus-visible:outline-1 focus-visible:outline-koma-accent";

export const chosenButton = cn(
  button,
  "border-primary bg-primary text-primary-foreground hover:bg-primary",
);

const countFormat = new Intl.NumberFormat("en-US");

const percentFormat = new Intl.NumberFormat("en-US", {
  maximumFractionDigits: 1,
});

const usdFormat = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
});

export const compactFormat = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});

const dateTimeFormat = new Intl.DateTimeFormat(undefined, {
  dateStyle: "medium",
  timeStyle: "short",
});

export function formatCount(value: number) {
  return countFormat.format(value);
}

export function formatMoney(micros: number) {
  return micros > 0 && micros < 10_000
    ? "<$0.01"
    : usdFormat.format(micros / 1_000_000);
}

export function plural(count: number, word: string) {
  return `${formatCount(count)} ${word}${count === 1 ? "" : "s"}`;
}

export function formatPercent(value: number) {
  return percentFormat.format(value);
}

export function formatDateTime(ms: number) {
  return dateTimeFormat.format(ms);
}

export function formatWindow(minutes: number) {
  if (minutes > 0 && minutes % 1440 === 0) return `${minutes / 1440}-day`;
  if (minutes > 0 && minutes % 60 === 0) return `${minutes / 60}-hour`;
  return `${minutes}-minute`;
}

const limitTone =
  "text-destructive dark:text-[color-mix(in_srgb,var(--destructive)_80%,var(--foreground))]";
const warningTone = "text-amber-800 dark:text-amber-400";

/** Marks a quota that is nearly used up. */
export function usedTone(used: number) {
  if (used >= 90) return `font-semibold ${limitTone}`;
  return used >= 80 ? `font-medium ${warningTone}` : "";
}

const STATES: Partial<Record<AccountState, string>> = {
  signedOut: "Not signed in",
  stale: "Login expired",
  throttled: "Status limited",
  exhausted: "Limit reached",
  ok: "Signed in",
};

/** Stands out when the account needs the person before it works again. */
export function stateTone(state?: AccountState) {
  if (state === "exhausted") return `font-medium ${limitTone}`;
  return state === "stale" || state === "signedOut"
    ? warningTone
    : "text-koma-dim";
}

export function authLabel(
  auth: string,
  hasQuota: boolean,
  state: AccountState = "unknown",
) {
  const known = STATES[state];
  if (known) return known;
  if (hasQuota) return "Signed in";
  const value = auth.trim().toLowerCase();
  if (value === "authenticated") return "Signed in";
  if (value === "notauthenticated") return "Not signed in";
  return "";
}

/** The name the host declares for an agent, or its id. */
export function providerName(provider: string, clients: Client[] = []) {
  return (
    clients.find((client) => client.provider === provider)?.name ?? provider
  );
}

/** "7-day · Gemini" for "Gemini weekly": the period is said once. */
export function quotaLabel(quota: {
  windowMinutes: number;
  label?: string | null;
}) {
  const span = formatWindow(quota.windowMinutes);
  const label = quota.label
    ?.trim()
    .split(/\s+/)
    .filter((word) => word !== span && !(span === "7-day" && word === "weekly"))
    .join(" ");
  return label ? `${span} · ${label}` : span;
}

/** A reading older than this no longer proves that an account has room. */
const ROOM_KNOWN_MS = 60 * 60_000;

export const DEFAULT_LOGIN = "Default login";

/**
 * What to do once the account of the next start is used up: another one that
 * was seen with room, the emptiest first. Only the person switches.
 */
export function limitAdvice(client: Client, now: number) {
  const accounts = client.accounts ?? [];
  const chosen = accounts.find((account) => account.selected);
  if (!accounts.length || (chosen ?? client).accountState !== "exhausted")
    return undefined;
  const others = [
    { account: null, label: DEFAULT_LOGIN, reading: client as Reading },
    ...accounts.map((a) => ({
      account: a.account,
      label: a.label,
      reading: a as Reading,
    })),
  ].filter((other) => other.account !== (chosen?.account ?? null));
  const room = others
    .filter(
      ({ reading }) =>
        reading.accountState === "ok" &&
        reading.quotas.length > 0 &&
        now - (reading.observedAt ?? 0) < ROOM_KNOWN_MS,
    )
    .map((other) => ({
      ...other,
      used: Math.max(...other.reading.quotas.map((quota) => quota.usedPercent)),
    }))
    .sort((a, b) => a.used - b.used);
  return {
    label: chosen?.label ?? DEFAULT_LOGIN,
    next: room[0],
    /** Another account may have room, but nobody asked lately. */
    unsure: others.some(
      ({ reading }) =>
        reading.accountState !== "signedOut" &&
        reading.accountState !== "stale" &&
        now - (reading.observedAt ?? 0) >= ROOM_KNOWN_MS,
    ),
  };
}

export function quotaSentence(client: {
  provider: string;
  quotaNote?: string | null;
}) {
  const note = client.quotaNote?.trim();
  if (note) return note;
  return "No quota reported yet.";
}

export function quotaAsOf(quotas: { at: number }[]) {
  return Math.max(...quotas.map((quota) => quota.at));
}

const MISSING: Record<string, string> = {
  pruned: "oldest records removed",
  skipped: "part of a log could not be read",
  past: "use before a session was first seen",
  reading: "still reading logs",
};

export function partialLabel(missing: string[] = []) {
  const reasons = missing.flatMap((reason) => MISSING[reason] ?? []);
  return ["Partial data", reasons.join(", ")].filter(Boolean).join(": ");
}

export const POLL_MS = 1000;

export const FOLLOW_MS = 5000;

export const REFRESH_MS = 15 * 60 * 1000;

export function pageVisible() {
  return (
    typeof document === "undefined" || document.visibilityState !== "hidden"
  );
}

export function isDenied(error: unknown) {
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

export function localDateInput(ms: number) {
  const date = new Date(ms);
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

export function parseDateInput(value: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!match) return null;
  const date = new Date(
    Number(match[1]),
    Number(match[2]) - 1,
    Number(match[3]),
  );
  return Number.isNaN(date.getTime()) ? null : date.getTime();
}

export function addLocalDays(ms: number, days: number) {
  const date = new Date(ms);
  return new Date(
    date.getFullYear(),
    date.getMonth(),
    date.getDate() + days,
  ).getTime();
}
