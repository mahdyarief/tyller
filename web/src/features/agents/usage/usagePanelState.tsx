import { errorMessage } from "@/core/errorMessage";
import { hasFullAccess } from "@/core/remoteWorkspace";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { UsagePanelProps } from "./UsagePanel";
import { localDateInput, pageVisible, POLL_MS, FOLLOW_MS, isDenied, REFRESH_MS, parseDateInput, addLocalDays, formatDateTime } from "./usageDisplay";
import type { UsageSnapshot, Action, Range } from "./usageDisplay";
import { merged, choicesOf, same, listed, emptySum, add, sessionsOf } from "./UsageSessions";

export function createUsagePanel(props: UsagePanelProps) {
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
  return {
    busy,
    denied,
    act,
    error,
    snapshot,
    quotaReset,
    range,
    setRange,
    customFrom,
    setCustomFrom,
    customTo,
    setCustomTo,
    chosen,
    provider,
    choices,
    setProvider,
    model,
    setModel,
    session,
    setSession,
    worker,
    setWorker,
    filtered,
    sessions,
    totals,
    canCollect,
    confirmClear,
    setConfirmClear,
  };
}
