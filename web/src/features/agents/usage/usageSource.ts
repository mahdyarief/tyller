import { errorMessage } from "@/core/errorMessage";
import { createEffect, createSignal, onCleanup } from "solid-js";
import {
  type AccountChange,
  type Action,
  FOLLOW_MS,
  isDenied,
  POLL_MS,
  pageVisible,
  REFRESH_MS,
  type UsageSnapshot,
} from "./usageDisplay";

type Row = UsageSnapshot["rows"][number];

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
    clients:
      JSON.stringify(old.clients) === JSON.stringify(next.clients)
        ? old.clients
        : next.clients,
    rows: quiet ? old.rows : next.rows,
  };
}

export type UsageRequest = (
  spaceId: string,
  action: Action,
  change?: AccountChange,
) => Promise<UsageSnapshot>;

export function createUsageSource(
  space: () => string | undefined,
  request: UsageRequest,
  panelOpen: () => boolean = () => true,
) {
  const [snapshot, setSnapshot] = createSignal<UsageSnapshot>();
  const [busy, setBusy] = createSignal<Action | null>(null);
  const [error, setError] = createSignal("");
  const [denied, setDenied] = createSignal(false);
  const [stale, setStale] = createSignal(false);
  const [now, setNow] = createSignal(Date.now());
  let generation = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let reading = false;
  let readDue = false;
  let refused = false;
  let refreshTimer: ReturnType<typeof setTimeout> | undefined;
  let due = 0;

  function schedule(current = snapshot()) {
    clearTimeout(timer);
    if (!space() || !pageVisible() || reading || denied() || !current) return;
    const pending = current.clients.some(
      (c) =>
        c.quotaPending ||
        c.inventoryPending ||
        c.accounts?.some((account) => account.quotaPending),
    );
    if (!pending && !(panelOpen() && current.enabled)) return;
    timer = setTimeout(
      () => void load(pending ? "read" : "follow", true),
      pending ? POLL_MS : FOLLOW_MS,
    );
  }

  async function load(action: Action, quiet = false, change?: AccountChange) {
    const id = space();
    if (!id || !pageVisible()) return;
    if (reading && quiet) {
      readDue ||= action === "read";
      return;
    }
    if (action !== "follow") {
      readDue = false;
      clearTimeout(refreshTimer);
      due = Date.now() + REFRESH_MS;
      refreshTimer = setTimeout(refresh, REFRESH_MS);
    }
    let result: UsageSnapshot | undefined;
    const turn = ++generation;
    clearTimeout(timer);
    reading = true;
    if (!quiet) setBusy(action);
    try {
      const response = await (change ? request(id, action, change) : request(id, action));
      if (turn !== generation) return;
      const old = snapshot();
      const next = { ...response };
      if (action === "follow" && old) next.clients = old.clients;
      else {
        setStale(false);
        next.clients = response.clients.map((client) => {
          if (
            /notauthenticated/i.test(client.auth) ||
            client.accountState === "signedOut" ||
            /not signed in/i.test(client.quotaNote ?? "")
          ) {
            return { ...client, quotas: [] };
          } else if (
            client.installed &&
            client.quotaNote &&
            // What this page still has is of the login before.
            client.defaultLogin !== "unchecked" &&
            !client.quotas.length
          ) {
            const previous = old?.clients.find(
              (c) => c.provider === client.provider,
            );
            if (previous) return { ...client, quotas: previous.quotas };
          }
          return client;
        });
      }
      result = merged(old, next);
      setSnapshot(result);
      setDenied(false);
      // A quiet poll must not take away why an account change was refused.
      if (!quiet) refused = false;
      if (!refused) setError("");
      return result;
    } catch (caught) {
      if (turn !== generation) return;
      // Refused, or not possible: what the panel shows is still true.
      if (action === "account") {
        refused = true;
        setError(errorMessage(caught));
      } else if (
        isDenied(caught) ||
        /not granted|wrong workspace|unknown workspace/i.test(
          errorMessage(caught),
        )
      ) {
        setSnapshot(undefined);
        setDenied(true);
        readDue = false;
        setError("");
      } else {
        if (action !== "follow") setStale(true);
        if (!quiet) setError(errorMessage(caught));
      }
    } finally {
      if (turn === generation) {
        reading = false;
        setBusy(null);
        if (action !== "follow") setNow(Date.now());
        if (readDue && action === "follow") void load("read", true);
        else schedule(result);
      }
    }
  }

  createEffect(space, () => {
    generation++;
    clearTimeout(refreshTimer);
    due = 0;
    reading = false;
    setSnapshot(undefined);
    setBusy(null);
    setDenied(false);
    setStale(false);
    setError("");
    clearTimeout(timer);
    void load("read");
  });
  createEffect(panelOpen, (open) => {
    if (open && denied()) void load("read");
    else schedule();
  });
  createEffect(
    () => [snapshot()?.clients, now()] as const,
    ([clients, time]) => {
      let reset = Infinity;
      for (const client of clients ?? []) {
        for (const q of [client, ...(client.accounts ?? [])].flatMap((c) => c.quotas)) {
          if (q.resetsAt && q.resetsAt > time)
            reset = Math.min(reset, q.resetsAt);
        }
      }
      if (!Number.isFinite(reset)) return;
      const clock = setTimeout(
        () => setNow(Date.now()),
        Math.min(REFRESH_MS, Math.max(0, reset - Date.now())),
      );
      return () => clearTimeout(clock);
    },
  );

  function refresh() {
    clearTimeout(timer);
    clearTimeout(refreshTimer);
    if (!pageVisible() || denied() || !space()) return;
    setNow(Date.now());
    const remaining = due - Date.now();
    if (remaining <= 0) void load("read", true);
    else {
      refreshTimer = setTimeout(refresh, remaining);
      schedule();
    }
  }
  document.addEventListener("visibilitychange", refresh);
  onCleanup(() => {
    generation++;
    clearTimeout(timer);
    clearTimeout(refreshTimer);
    document.removeEventListener("visibilitychange", refresh);
  });
  return { snapshot, busy, error, denied, stale, now, load };
}

export type UsageSource = ReturnType<typeof createUsageSource>;
