import { hasFullAccess } from "@/core/remoteWorkspace";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { UsagePanelProps } from "./UsagePanel";
import { add, choicesOf, emptySum, listed, same, sessionsOf } from "./UsageSessions";
import type { AccountChange, Action, Range } from "./usageDisplay";
import { addLocalDays, localDateInput, parseDateInput } from "./usageDisplay";
import { createUsageSource } from "./usageSource";

export function createUsagePanel(props: UsagePanelProps) {
  const canCollect = () => !props.remote || hasFullAccess();
  const source = props.source ?? createUsageSource(() => props.spaceId, props.request);
  const { snapshot, busy, error, denied } = source;
  const [range, setRange] = createSignal<Range>("day");
  const initialDay = localDateInput(Date.now());
  const [customFrom, setCustomFrom] = createSignal(initialDay);
  const [customTo, setCustomTo] = createSignal(initialDay);
  const [provider, setProvider] = createSignal("");
  const [model, setModel] = createSignal("");
  const [session, setSession] = createSignal("");
  const [worker, setWorker] = createSignal("");
  const [confirmClear, setConfirmClear] = createSignal(false);

  createEffect(
    () => props.spaceId,
    () => {
      setConfirmClear(false);
      setProvider("");
      setModel("");
      setSession("");
      setWorker("");
    },
  );

  async function act(action: Action) {
    if (busy()) return;
    setConfirmClear(false);
    await source.load(action);
  }

  /** Resolves to true once the change is made. */
  async function changeAccount(change: AccountChange) {
    if (busy()) return false;
    const result = await source.load("account", false, change);
    if (result?.openedTab != null) props.openTab?.(result.openedTab);
    return !!result;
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
  const choices = createMemo(() => choicesOf(rows(), snapshot()?.clients ?? []), {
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

  // Counts down between two readings, without a request.
  const [tick, setTick] = createSignal(0);
  const clock = setInterval(() => setTick(Date.now()), 30_000);
  onCleanup(() => clearInterval(clock));
  const now = () => Math.max(source.now(), tick());
  return {
    busy,
    denied,
    act,
    changeAccount,
    error,
    snapshot,
    now,
    stale: source.stale,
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
