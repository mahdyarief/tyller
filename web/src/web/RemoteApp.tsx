import {
  createEffect,
  createMemo,
  createSignal,
  Show,
  untrack,
} from "solid-js";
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
  type RemoteTab,
  type TabsSnapshotController,
} from "./tabs";
import { RemoteTerminal } from "./terminal/RemoteTerminal";
import { PanePicker, TabList } from "./MonitorTabList";
import {
  filterGroups,
  groupBySpace,
  newlyWaiting,
  notificationsSupported,
  pickCurrent,
  readStorage,
  saveFit,
  saveSelection,
  tabKey,
  waitingTabs,
} from "./monitorTabs";

export {
  SPACE_COLORS,
  spaceInitial,
  type Group,
  groupAccent,
  waitingTabs,
  attentionCount,
  newlyWaiting,
  notificationsSupported,
  filterGroups,
  groupBySpace,
  shortCwd,
  needsCloseConfirm,
  tabKey,
  pickCurrent,
} from "./monitorTabs";

export const UNASSIGNED_MESSAGE =
  "No spaces assigned. Ask the desktop owner to grant access.";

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
