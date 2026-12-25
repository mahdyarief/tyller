import { createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { displayAgent } from "@/features/agents/lib/format";
import { isTabGone } from "@/core/errorMessage";
import {
  fetchDevice,
  normalizeDevice,
  RemoteError,
  requestTabAction,
  type Device,
  type Grant,
} from "./api";
import {
  activePane,
  panes,
  createTabsSnapshot,
  type RemotePane,
  type RemoteTab,
  type TabsSnapshotController,
} from "./tabs";
import { RemoteTerminal } from "./terminal/RemoteTerminal";

export const UNASSIGNED_MESSAGE =
  "No spaces assigned. Ask the desktop owner to grant access.";

const STATE_LABEL: Record<string, string> = {
  working: "running",
  attention: "waiting",
  finished: "done",
  idle: "idle",
  quiet: "quiet",
};

const STATE_COLOR: Record<string, string> = {
  working: "bg-emerald-500",
  attention: "bg-amber-500",
  finished: "bg-sky-500",
  idle: "bg-muted-foreground",
};

/** Decorative per-space accents (same palette the desktop uses). */
export const SPACE_COLORS = [
  "oklch(0.62 0.17 254)",
  "oklch(0.60 0.18 296)",
  "oklch(0.65 0.16 162)",
  "oklch(0.74 0.16 78)",
  "oklch(0.64 0.20 18)",
  "oklch(0.68 0.13 212)",
  "oklch(0.68 0.18 44)",
  "oklch(0.66 0.19 350)",
] as const;

export function spaceInitial(name: string): string {
  const ch = name.trim()[0];
  return ch ? ch.toUpperCase() : "?";
}

export type Group = {
  key: string;
  label: string;
  workspace: string;
  host: "desktop" | "browser";
  spaceId?: string;
  color?: number;
  tabs: RemoteTab[];
};

export function groupAccent(group: Pick<Group, "key" | "color">): string {
  if (group.color != null && SPACE_COLORS[group.color]) {
    return SPACE_COLORS[group.color]!;
  }
  let hash = 0;
  for (const ch of group.key) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
  return SPACE_COLORS[hash % SPACE_COLORS.length]!;
}

export function waitingTabs(tabs: readonly RemoteTab[]): RemoteTab[] {
  return tabs.filter((tab) => tab.agent?.state === "attention");
}

export function attentionCount(tabs: readonly RemoteTab[]): number {
  return waitingTabs(tabs).length;
}

export function newlyWaiting(
  previous: readonly RemoteTab[],
  next: readonly RemoteTab[],
): RemoteTab[] {
  const before = new Map(previous.map((tab) => [tabKey(tab), tab.agent?.state]));
  return next.filter(
    (tab) => tab.agent?.state === "attention" && before.get(tabKey(tab)) !== "attention",
  );
}

export function notificationsSupported(): boolean {
  return (
    typeof window !== "undefined" &&
    window.isSecureContext &&
    "Notification" in window
  );
}

export function filterGroups(groups: readonly Group[], query: string): Group[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...groups];
  return groups
    .map((group) => ({
      ...group,
      tabs: group.tabs.filter((tab) =>
        [tab.title, group.label, tab.cwd ?? ""].some((text) =>
          text.toLowerCase().includes(needle),
        ),
      ),
    }))
    .filter((group) => group.tabs.length > 0);
}

export function groupBySpace(tabs: readonly RemoteTab[]): Group[] {
  const groups = new Map<string, Group>();
  for (const tab of tabs) {
    const workspace = tab.workspace?.label ?? "Local";
    const key = tab.spaceId ?? `${tab.window}:${tab.workspace?.key ?? "local"}`;
    const group = groups.get(key) ?? {
      key,
      label: tab.spaceName || workspace,
      workspace,
      host: tab.window.startsWith("remote-") ? "browser" : "desktop",
      spaceId: tab.spaceId,
      color: tab.spaceColor,
      tabs: [] as RemoteTab[],
    };
    group.tabs.push(tab);
    groups.set(key, group);
  }
  const waitingFirst = (group: Group) =>
    group.tabs.some((tab) => tab.agent?.state === "attention") ? 0 : 1;
  return [...groups.values()].sort(
    (left, right) =>
      waitingFirst(left) - waitingFirst(right) || left.label.localeCompare(right.label),
  );
}

export function shortCwd(cwd: string | undefined): string | null {
  if (!cwd) return null;
  const parts = cwd.split(/[\\/]/).filter(Boolean);
  if (parts.length <= 2) return cwd;
  return `…/${parts.slice(-2).join("/")}`;
}

export function needsCloseConfirm(tab: RemoteTab): boolean {
  return tab.agent?.state === "working" || tab.agent?.state === "attention";
}

export function tabKey(tab: RemoteTab): string {
  return tab.spaceId ? `${tab.spaceId}:${tab.id}` : `${tab.window}:${tab.id}`;
}

export function pickCurrent(
  tabs: readonly RemoteTab[],
  selectedKey: string | null,
): RemoteTab | null {
  if (selectedKey) {
    const exact = tabs.find((tab) => tabKey(tab) === selectedKey);
    if (exact) return exact;
    const separator = selectedKey.indexOf(":");
    const space = separator === -1 ? "" : selectedKey.slice(0, separator);
    const inSpace = tabs.find((tab) => tab.spaceId === space);
    if (inSpace) return inSpace;
  }
  return tabs[0] ?? null;
}

const SELECTION_KEY = "tyller.monitor.selection";
const COLLAPSED_KEY = "tyller.monitor.collapsed";
const FIT_KEY = "tyller.monitor.fit";

function readStorage(): { selection: string | null; collapsed: Set<string>; fit: boolean } {
  let selection: string | null = null;
  let collapsed = new Set<string>();
  let fit = false;
  try {
    selection = localStorage.getItem(SELECTION_KEY);
    const stored: unknown = JSON.parse(localStorage.getItem(COLLAPSED_KEY) ?? "[]");
    if (Array.isArray(stored)) {
      collapsed = new Set(stored.filter((k): k is string => typeof k === "string"));
    }
    fit = localStorage.getItem(FIT_KEY) === "1";
  } catch {
    // storage unavailable: defaults
  }
  return { selection, collapsed, fit };
}

function saveSelection(key: string): void {
  try { localStorage.setItem(SELECTION_KEY, key); } catch { /* forgotten on reload */ }
}
function saveCollapsed(keys: Set<string>): void {
  try { localStorage.setItem(COLLAPSED_KEY, JSON.stringify([...keys])); } catch { /* forgotten */ }
}
function saveFit(on: boolean): void {
  try { localStorage.setItem(FIT_KEY, on ? "1" : "0"); } catch { /* forgotten */ }
}

function AgentChip(props: { tab: RemoteTab }) {
  const state = () => props.tab.agent?.state;
  const kind = () => props.tab.agent?.kind ?? "agent";
  return (
    <Show when={state()}>
      {(s) => (
        <span class="flex shrink-0 items-center gap-1 text-[10px] text-muted-foreground">
          <svg viewBox="0 0 16 16" aria-hidden="true" class="size-3">
            <path d="M8 1l1.7 4.3L14 7l-4.3 1.7L8 13 6.3 8.7 2 7l4.3-1.7z" fill="currentColor" opacity="0.7" />
          </svg>
          <span class={`size-1.5 rounded-full ${STATE_COLOR[s()] ?? STATE_COLOR.idle}`} />
          {kind().startsWith("custom-") ? displayAgent(kind()) : kind()}{" "}
          {props.tab.agent?.silent && s() === "idle"
            ? "running"
            : (STATE_LABEL[s()] ?? "")}
        </span>
      )}
    </Show>
  );
}

function TabDetailsText(props: { tab: RemoteTab }): string {
  const cwd = shortCwd(props.tab.cwd);
  const count = panes(props.tab).length;
  return [cwd, count > 1 ? `${count} panes` : null, props.tab.mode === "blocks" ? "blocks" : null]
    .filter(Boolean)
    .join(" · ");
}

function TabButton(props: {
  tab: RemoteTab;
  active: boolean;
  onSelect: () => void;
  onClose: (() => void) | null;
}) {
  const [confirming, setConfirming] = createSignal(false);
  const details = () => TabDetailsText(props);
  return (
    <div class={`flex w-full items-stretch gap-2 rounded pr-1 text-xs ${props.active ? "bg-accent text-accent-foreground" : "hover:bg-accent/50"}`}>
      <button
        type="button"
        onClick={() => { setConfirming(false); props.onSelect(); }}
        class="flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-left"
      >
        <span class="flex min-w-0 flex-1 flex-col">
          <span class="truncate">{props.tab.title}</span>
          <Show when={details()}>
            <span class="truncate text-[10px] text-muted-foreground" title={props.tab.cwd}>{details()}</span>
          </Show>
        </span>
        <AgentChip tab={props.tab} />
      </button>
      <Show when={props.onClose}>
        <Show
          when={confirming()}
          fallback={
            <button
              type="button"
              onClick={() => {
                if (needsCloseConfirm(props.tab)) setConfirming(true);
                else props.onClose?.();
              }}
              aria-label={`Close ${props.tab.title}`}
              data-remote-touch-target=""
              class="rounded-md px-1.5 text-muted-foreground hover:bg-background hover:text-foreground"
            >
              ×
            </button>
          }
        >
          <span class="flex shrink-0 items-center gap-0.5 text-[10px]">
            <span class="text-muted-foreground">Close?</span>
            <button
              type="button"
              onClick={() => { props.onClose?.(); setConfirming(false); }}
              aria-label={`Close ${props.tab.title}`}
              data-remote-touch-target=""
              class="rounded-md px-1.5 font-medium text-destructive hover:bg-background"
            >
              Close
            </button>
            <button
              type="button"
              onClick={() => setConfirming(false)}
              data-remote-touch-target=""
              class="rounded-md px-1.5 text-muted-foreground hover:bg-background hover:text-foreground"
            >
              Cancel
            </button>
          </span>
        </Show>
      </Show>
    </div>
  );
}

function TabList(props: {
  groups: Group[];
  currentKey: string | null;
  onSelect: (tab: RemoteTab) => void;
  onClose: ((tab: RemoteTab) => void) | null;
  onNew: ((group: Group) => void) | null;
}) {
  const initial = readStorage();
  const [collapsed, setCollapsed] = createSignal<Set<string>>(initial.collapsed);
  const toggle = (key: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      saveCollapsed(next);
      return next;
    });
  return (
    <div class="flex flex-col gap-3 p-2">
      <For each={props.groups}>
        {(group) => {
          const accent = () => groupAccent(group);
          const open = () => !collapsed().has(group.key);
          return (
            <section>
              <div class="flex items-start gap-1 px-1 pb-1">
                <button
                  type="button"
                  onClick={() => toggle(group.key)}
                  aria-expanded={open() ? "true" : "false"}
                  class="flex min-w-0 flex-1 items-start gap-1.5 rounded-md px-1 py-0.5 text-left hover:bg-accent"
                >
                  <span aria-hidden="true" class={`mt-1 w-2 shrink-0 text-[9px] text-muted-foreground transition-transform ${open() ? "rotate-90" : ""}`}>▶</span>
                  <span
                    aria-hidden="true"
                    class="mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-[5px] text-[10px] font-semibold"
                    style={{ color: accent(), "background-color": `color-mix(in oklch, ${accent()} 16%, transparent)`, "box-shadow": `inset 0 0 0 1px color-mix(in oklch, ${accent()} 35%, transparent)` }}
                  >
                    {spaceInitial(group.label)}
                  </span>
                  <span class="min-w-0 flex-1">
                    <span class="flex items-center gap-1 text-xs font-semibold">
                      <Show when={attentionCount(group.tabs) > 0}>
                        <span aria-hidden="true" class="tyller-attention-pulse size-1.5 shrink-0 rounded-full bg-amber-500" />
                      </Show>
                      <span class="truncate">{group.label}</span>
                    </span>
                    <span class="block truncate text-[10px] text-muted-foreground">
                      {[group.label === group.workspace ? null : group.workspace, group.host === "browser" ? "in a browser" : "on the desktop", `${group.tabs.length} ${group.tabs.length === 1 ? "tab" : "tabs"}`].filter(Boolean).join(" · ")}
                    </span>
                  </span>
                </button>
                <Show when={props.onNew}>
                  <button
                    type="button"
                    onClick={() => props.onNew?.(group)}
                    aria-label={`New terminal in ${group.label}`}
                    class="rounded-md px-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                  >
                    +
                  </button>
                </Show>
              </div>
              <Show when={open()}>
                <ul class="ml-3 flex flex-col gap-0.5 border-l-2 pl-1" style={{ "border-color": `color-mix(in oklch, ${accent()} 45%, transparent)` }}>
                  <For each={group.tabs}>
                    {(tab) => (
                      <li>
                        <TabButton tab={tab} active={tabKey(tab) === props.currentKey} onSelect={() => props.onSelect(tab)} onClose={props.onClose ? () => props.onClose?.(tab) : null} />
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </section>
          );
        }}
      </For>
    </div>
  );
}

function PanePicker(props: {
  list: RemotePane[];
  selected: number | null;
  onSelect: (pane: RemotePane) => void;
}) {
  return (
    <Show when={props.list.length >= 2}>
      <div class="absolute inset-x-0 top-0 z-10 flex justify-center gap-1 p-1">
        <For each={props.list}>
          {(pane, index) => (
            <button
              type="button"
              onClick={() => props.onSelect(pane)}
              class={`rounded-md px-2 py-0.5 text-[10px] ${pane.leafId === props.selected ? "bg-primary text-primary-foreground" : "bg-black/60 text-white"}`}
            >
              pane {index() + 1}
            </button>
          )}
        </For>
      </div>
    </Show>
  );
}

export function MonitorAppSwitch(props: { grant: Grant }) {
  const [hint, setHint] = createSignal(false);
  return (
    <nav aria-label="View" class="relative flex shrink-0 items-center rounded-lg bg-muted/60 p-0.5 text-[11px]">
      <span aria-current="page" class="rounded-md bg-background px-2 py-0.5 font-medium text-foreground shadow-xs">Monitor</span>
      <Show
        when={props.grant.app}
        fallback={
          <button
            type="button"
            aria-disabled="true"
            aria-expanded={hint() ? "true" : "false"}
            title="Ask a full-access device to turn on App for this one."
            onClick={() => setHint((open) => !open)}
            class="rounded-md px-2 py-0.5 text-muted-foreground/60"
          >
            App
          </button>
        }
      >
        <a href="/app/" class="rounded-md px-2 py-0.5 text-muted-foreground hover:bg-background hover:text-foreground">App</a>
      </Show>
      <Show when={hint()}>
        <span role="status" class="absolute top-full right-0 z-20 mt-1 max-w-56 rounded-md border bg-card px-2 py-1 text-[10px] whitespace-normal text-muted-foreground shadow-sm">
          Ask a full-access device to turn on App for this one.
        </span>
      </Show>
    </nav>
  );
}

/**
 * The paired view: tabs grouped by space and the selected terminal.
 * Grant matrix: input gates typing/resize; tabs gates new/close;
 * app gates the full-app link. On a phone the list is a drawer.
 */
export default function RemoteApp(props: {
  device: Device;
  onUnauthorized?: () => void;
  tabs?: TabsSnapshotController;
  onDeviceRefresh?: (device: Device) => void;
}) {
  const tabs = props.tabs ?? createTabsSnapshot();
  const initial = readStorage();
  const [selectedKey, setSelectedKey] = createSignal<string | null>(initial.selection);
  const [leafByTab, setLeafByTab] = createSignal<Record<string, number>>({});
  const [drawer, setDrawer] = createSignal(false);
  const [typing, setTyping] = createSignal(false);
  const [fit, setFit] = createSignal(initial.fit);
  const [actionError, setActionError] = createSignal<string | null>(null);
  const [query, setQuery] = createSignal("");
  const [notifyOn, setNotifyOn] = createSignal(false);
  const [notifyBlocked, setNotifyBlocked] = createSignal(false);
  const [pendingSelect, setPendingSelect] = createSignal<{
    spaceId: string | null;
    tabId: number;
  } | null>(null);
  let previousTabs: readonly RemoteTab[] = [];
  const manageTabs = () => props.device.grant.tabs;
  const unassigned = () =>
    tabs.status() === "unassigned" ||
    tabs.status() === "denied" ||
    props.device.assigned === false;

  const act = (action: Parameters<typeof requestTabAction>[0]) => {
    setActionError(null);
    // Stamp with the latest delivered snapshot version at dispatch time.
    const base = tabs.snapshot()?.version ?? null;
    const applyResult = (tabId: number | null) => {
      if (tabId === null) return;
      if (action.action === "new") {
        setPendingSelect({ spaceId: action.spaceId, tabId });
      } else if (action.action === "close") {
        const key = action.spaceId
          ? `${action.spaceId}:${action.tabId}`
          : null;
        if (key && key === selectedKey()) setSelectedKey(null);
      }
    };
    void requestTabAction(action, base, tabs.nonce())
      .then(applyResult)
      .catch(async (error: unknown) => {
        const status = error instanceof RemoteError ? error.status : 0;
        if (status === 401) {
          setActionError(error instanceof Error ? error.message : String(error));
          props.onUnauthorized?.();
          return;
        }
        if (status === 403) {
          setActionError(error instanceof Error ? error.message : String(error));
          tabs.refresh();
          return;
        }
        if (status === 409) {
          // Stale stamp: refresh once, wait for a newer snapshot version,
          // then retry the mutation exactly once with the fresh stamp.
          tabs.refresh();
          const deadline = Date.now() + 3000;
          let fresh: number | null = null;
          while (Date.now() < deadline) {
            const current = tabs.snapshot()?.version ?? null;
            if (current !== null && current !== base) {
              fresh = current;
              break;
            }
            await new Promise((resolve) => setTimeout(resolve, 25));
          }
          if (fresh !== null) {
            try {
              applyResult(
                await requestTabAction(action, fresh, tabs.nonce()),
              );
              return;
            } catch (retryError) {
              error = retryError;
            }
          }
        }
        if (isTabGone(error)) return;
        setActionError(error instanceof Error ? error.message : String(error));
      });
  };

  const retryAccess = () => {
    setActionError(null);
    void fetchDevice()
      .then((me) => {
        if (!me) {
          props.onUnauthorized?.();
          return;
        }
        props.onDeviceRefresh?.(normalizeDevice(me));
        if (!me.assigned) return;
        tabs.retry();
      })
      .catch((error: unknown) => {
        setActionError(error instanceof Error ? error.message : String(error));
      });
  };

  const groups = createMemo(() =>
    groupBySpace((tabs.snapshot()?.tabs ?? []).filter((tab) => tab.kind === "terminal" && panes(tab).length > 0)),
  );
  const terminals = createMemo(() => groups().flatMap((group) => group.tabs));
  const current = createMemo(() => pickCurrent(terminals(), selectedKey()));
  const key = createMemo(() => (current() ? tabKey(current()!) : null));
  const pane = createMemo(() => {
    const tab = current();
    if (!tab) return null;
    const wanted = leafByTab()[key() ?? ""];
    return panes(tab).find((c) => c.leafId === wanted) ?? activePane(tab);
  });
  const ptyId = createMemo(() => pane()?.ptyId ?? null);
  const waiting = createMemo(() => waitingTabs(terminals()));
  const filtered = createMemo(() => filterGroups(groups(), query()));

  const select = (tab: RemoteTab) => {
    const next = tabKey(tab);
    setSelectedKey(next);
    saveSelection(next);
    setDrawer(false);
  };

  createEffect(waiting, (list) => {
    document.title = list.length > 0 ? `(${list.length}) Tyller` : "Tyller";
  });

  createEffect(tabs.snapshot, (snapshot) => {
    const next = snapshot?.tabs ?? [];
    const fresh = newlyWaiting(previousTabs, next);
    previousTabs = next;
    if (!untrack(notifyOn) || !notificationsSupported() || document.visibilityState !== "hidden") return;
    for (const tab of fresh) {
      try {
        new Notification(tab.title, { body: `${tab.spaceName ?? "A space"} needs you`, tag: tabKey(tab) });
      } catch { /* pill and title still say it */ }
    }
  });

  const toggleNotifications = async () => {
    if (notifyOn()) { setNotifyOn(false); return; }
    try {
      const permission = await Notification.requestPermission();
      if (permission === "granted") setNotifyOn(true);
      else setNotifyBlocked(true);
    } catch { setNotifyBlocked(true); }
  };

  // 401/revoked: cleared state, parent returns to pairing via /api/me.
  // Authenticated denial (403/empty scope) is stable: render a denied
  // state in the nav/section below and never reload-loop.
  createEffect(tabs.status, (status) => {
    if (status === "revoked") {
      setSelectedKey(null);
      setLeafByTab({});
      setPendingSelect(null);
      props.onUnauthorized?.();
    }
  });

  // Select the actual tab id delivered by POST /api/tabs once it appears.
  createEffect(
    () => [tabs.snapshot(), pendingSelect()] as const,
    ([snapshot, pending]) => {
      if (!pending) return;
      const list = snapshot?.tabs ?? [];
      const match = list.find(
        (tab) =>
          tab.kind === "terminal" &&
          tab.id === pending.tabId &&
          (pending.spaceId === null || tab.spaceId === pending.spaceId),
      );
      if (!match) return;
      const next = tabKey(match);
      setSelectedKey(next);
      saveSelection(next);
      setPendingSelect(null);
    },
  );

  createEffect(actionError, (error) => {
    if (!error) return;
    const timer = setTimeout(() => setActionError(null), 6_000);
    return () => clearTimeout(timer);
  });

  const list = () => (
    <>
      <Show when={terminals().length > 8}>
        <div class="p-2 pb-0">
          <input
            type="search"
            value={query()}
            onInput={(event) => setQuery(event.currentTarget.value)}
            placeholder="Filter tabs"
            aria-label="Filter tabs"
            class="w-full rounded border border-border bg-background px-2 py-1 text-xs"
          />
        </div>
      </Show>
      <Show
        when={filtered().length > 0}
        fallback={<p class="p-3 text-xs text-muted-foreground">No match</p>}
      >
        <TabList
          groups={filtered()}
          currentKey={key()}
          onSelect={select}
          onClose={manageTabs() ? (tab) => act({ action: "close", window: tab.window, spaceId: tab.spaceId, tabId: tab.id }) : null}
          onNew={manageTabs() ? (group) => { if (group.spaceId) act({ action: "new", spaceId: group.spaceId, mode: "terminal" }); } : null}
        />
      </Show>
    </>
  );

  return (
    <main class="flex h-dvh flex-col bg-background text-foreground">
      <header
        class="flex min-w-0 items-center gap-2 border-b border-border px-3 py-2"
        style={{
          "padding-top": "max(0.5rem, env(safe-area-inset-top))",
          "padding-left": "max(0.75rem, env(safe-area-inset-left))",
          "padding-right": "max(0.75rem, env(safe-area-inset-right))",
        }}
      >
        <button type="button" class="rounded-md px-2 py-1 text-xs hover:bg-accent md:hidden" aria-label="Show tabs" onClick={() => setDrawer(true)}>☰</button>
        <span
          role="status"
          aria-label={`Connection: ${tabs.status()}`}
          title={`Connection: ${tabs.status()}`}
          class={`size-1.5 shrink-0 rounded-full ${tabs.status() === "live" ? "bg-emerald-500" : "animate-pulse bg-amber-500"}`}
        />
        <h1 class="min-w-0 flex-1 truncate text-sm font-semibold">
          <Show when={current()?.spaceName}>
            <span class="font-normal text-muted-foreground">{current()?.spaceName} / </span>
          </Show>
          {current()?.title ?? "Tyller Remote"}
        </h1>
        <Show when={waiting().some((tab) => tabKey(tab) !== key())}>
          <button
            type="button"
            onClick={() => {
              const first = waiting().find((tab) => tabKey(tab) !== key());
              if (first) select(first);
            }}
            class="tyller-attention-pulse shrink-0 rounded-md bg-amber-500/15 px-2 py-0.5 text-[11px] text-amber-700"
          >
            {waiting().length} waiting
          </button>
        </Show>
        <MonitorAppSwitch grant={props.device.grant} />
        <Show when={props.device.grant.input}>
          <button
            type="button"
            title="Resize the terminal to this screen. Other views of it follow."
            aria-pressed={fit() ? "true" : "false"}
            onClick={() => { const next = !fit(); setFit(next); saveFit(next); }}
            class={`shrink-0 rounded-md px-2 py-1 text-xs ${fit() ? "bg-primary text-primary-foreground" : "hover:bg-accent"}`}
          >
            Fit
          </button>
          <button
            type="button"
            aria-pressed={typing() ? "true" : "false"}
            onClick={() => setTyping((v) => !v)}
            class={`shrink-0 rounded-md px-2 py-1 text-xs ${typing() ? "bg-primary text-primary-foreground" : "hover:bg-accent"}`}
          >
            {typing() ? "Typing" : "Type"}
          </button>
        </Show>
        <span class="hidden max-w-40 shrink-0 truncate text-xs text-muted-foreground sm:inline">{props.device.name}</span>
      </header>

      <Show when={actionError()}>
        <p role="alert" class="border-b border-destructive/40 bg-destructive/10 px-3 py-1.5 text-xs text-destructive">{actionError()}</p>
      </Show>
      <Show when={tabs.status() === "reconnecting"}>
        <p role="status" class="border-b border-border/60 px-3 py-1 text-[11px] text-muted-foreground">Reconnecting…</p>
      </Show>
      <Show when={unassigned()}>
        <p role="alert" class="flex flex-wrap items-center gap-2 border-b border-destructive/40 bg-destructive/10 px-3 py-1.5 text-xs text-destructive">
          {UNASSIGNED_MESSAGE}{" "}
          <button type="button" class="underline" onClick={retryAccess}>
            Retry
          </button>
        </p>
      </Show>

      <div class="relative flex min-h-0 flex-1">
        <nav aria-label="Tabs" class="hidden w-64 shrink-0 overflow-y-auto border-r border-border md:block">
          <Show
            when={groups().length > 0}
            fallback={<p class="p-3 text-xs text-muted-foreground">{unassigned() ? "" : tabs.status() === "live" ? "No terminal tabs are open on the desktop." : "Looking for terminals…"}</p>}
          >
            {list()}
          </Show>
        </nav>

        <Show when={drawer()}>
          <div class="absolute inset-0 z-20 flex md:hidden">
            <div class="w-[85vw] max-w-72 overflow-y-auto border-r border-border bg-card" style={{ "padding-left": "env(safe-area-inset-left)" }}>
              <p class="truncate border-b border-border/60 px-3 py-2 text-[11px] text-muted-foreground">{props.device.name}</p>
              <Show
                when={notificationsSupported()}
                fallback={<p class="border-b border-border/60 px-3 py-2 text-[10px] text-muted-foreground">Turn on HTTPS in Settings → Remote for notifications.</p>}
              >
                <button type="button" onClick={() => void toggleNotifications()} aria-pressed={notifyOn() ? "true" : "false"} class="w-full border-b border-border/60 px-3 py-1 text-left text-[11px] text-muted-foreground hover:bg-accent">
                  Notify me when an agent waits: {notifyOn() ? "On" : "Off"}
                </button>
              </Show>
              <Show when={notifyBlocked()}>
                <p role="status" class="px-3 py-1 text-[10px] text-amber-600">The browser blocked notifications.</p>
              </Show>
              <Show when={groups().length > 0} fallback={<p class="p-3 text-xs text-muted-foreground">{tabs.status() === "live" && !unassigned() ? "No terminal tabs are open on the desktop." : "No terminal tabs yet."}</p>}>
                {list()}
              </Show>
            </div>
            <button type="button" aria-label="Close tabs" onClick={() => setDrawer(false)} class="flex-1 bg-black/40" />
          </div>
        </Show>

        <section class="relative min-h-0 min-w-0 flex-1">
          <PanePicker
            list={current() ? panes(current()!) : []}
            selected={pane()?.leafId ?? null}
            onSelect={(next) => { if (key()) setLeafByTab((map) => ({ ...map, [key()!]: next.leafId })); }}
          />
          <Show
            when={ptyId()}
            keyed
            fallback={<p class="p-4 text-sm text-muted-foreground">{unassigned() ? "" : tabs.status() === "live" ? "This tab has no live terminal yet." : "Connecting to Tyller…"}</p>}
          >
            {(id) => (
              <Show when={current()}>
                {(tab) => (
                  <RemoteTerminal
                    ptyId={id}
                    blocks={tab().mode === "blocks"}
                    typing={typing() && props.device.grant.input}
                    canResize={fit() && props.device.grant.input}
                    documentNonce={tabs.nonce()}
                  />
                )}
              </Show>
            )}
          </Show>
        </section>
      </div>
    </main>
  );
}
