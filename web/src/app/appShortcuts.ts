import { runPaneAction } from "@/app/appParts";
import type { AppTabs } from "@/app/appTabs";
import { createAppWorkNotices } from "@/app/appWorkNotices";
import { reportError } from "@/app/close";
import { commands } from "@/core/commands";
import {
  installShortcuts,
  SHELL_KEYS,
  type ShortcutHandlers,
  shellShortcutDisabled,
  shortcutLabel,
  tabDigit,
} from "@/features/shortcuts";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";

/** Zoom, Settings and the keyboard shortcuts. */
export function createAppShortcuts(app: AppTabs, openChat: () => void) {
  const {
    prefs,
    remote,
    props,
    act,
    workspace,
    meta,
    switchRemoteSpace,
    active,
    nextCard,
    cards,
    pane,
    terminal,
    open,
    setDialog,
    requestClose,
    switcher,
    setOverview,
    splitByKey,
    shownTabId,
    hasCards,
    joinWithNeighbour,
    swap,
    sidebar,
    paneRuntime,
    setZen,
    setPalette,
    summary,
    entities,
    activateAgent,
    agentsContext,
    close,
    refs,
    later,
  } = app;
  createAppWorkNotices(app, openChat);
  const zoomLevel = () => (prefs ?? app.remotePrefs)?.value?.zoomLevel ?? 1;
  function zoom(delta: number) {
    const current = zoomLevel();
    const next =
      delta === 0
        ? 1
        : Math.max(0.5, Math.min(2, Math.round((current + delta) * 100) / 100));
    if (current !== next)
      void commands
        .settingsUpdate({ zoomLevel: next }, null)
        .catch(reportError);
  }
  createEffect(zoomLevel, (value) => {
    document.documentElement.style.setProperty("--app-zoom", String(value));
    return () => document.documentElement.style.removeProperty("--app-zoom");
  });
  // /app/ shows Settings over the page, addressed by `#settings/<tab>` as
  // the React build did, so Back closes it.
  const settingsHash = () => {
    const hash = location.hash;
    if (!hash.startsWith("#settings")) return null;
    return hash.slice("#settings".length).replace(/^\//, "") || "general";
  };
  const [remoteSettings, setRemoteSettings] = createSignal<string | null>(
    remote ? settingsHash() : null,
  );
  if (remote) {
    const onHash = () => setRemoteSettings(settingsHash());
    window.addEventListener("hashchange", onHash);
    onCleanup(() => window.removeEventListener("hashchange", onHash));
  }
  const settings = (section: string | null = null) => {
    if (remote) {
      location.hash = section ? `#settings/${section}` : "#settings";
      return;
    }
    void commands.openSettingsWindow(section).catch(reportError);
  };
  later.settings = settings;
  function cycleSpace(delta: number) {
    if (props.spaceWindowId) return;
    if (!remote) return act({ kind: "cycleSpace", step: delta > 0 ? "next" : "previous" });
    const spaces = workspace()?.spaces ?? [];
    if (spaces.length < 2) return;
    const index = spaces.findIndex((s) => s.id === meta()?.id);
    switchRemoteSpace(spaces[(index + delta + spaces.length) % spaces.length].id);
  }
  /** The next pane of a split tab, else the next card. */
  function cyclePane(forward: boolean) {
    const tab = active();
    const card = nextCard(forward ? 1 : -1);
    if (cards.many() && card && !(tab?.kind === "terminal" && tab.tree.kind === "split"))
      return later.focusTab(card.activeTabId);
    pane({ kind: "cycle", forward });
  }
  const shellHandlers: ShortcutHandlers = {
    "tab.new": () => terminal(),
    "tab.newBlock": () => terminal(true),
    "tab.newPrivate": () => terminal(false, true),
    "tab.newPreview": () => open({ kind: "preview", url: "" }),
    "tab.newEditor": () => setDialog({ kind: "editor" }),
    "tab.close": () => {
      const tab = active();
      if (tab)
        requestClose(
          tab.kind === "terminal" && tab.tree.kind === "split"
            ? { kind: "leaf", leafId: tab.activeLeafId }
            : { kind: "tab", tabId: tab.id },
        );
    },
    "tab.next": () => switcher.step(1),
    "tab.prev": () => switcher.step(-1),
    "tab.selectByIndex": (event) => {
      const id = meta()?.id,
        digit = tabDigit(event, event.shiftKey);
      if (id && digit)
        act({ kind: "focusTabByIndex", spaceId: id, index: digit - 1 });
    },
    "space.overview": () => setOverview(true),
    "space.next": () => cycleSpace(1),
    "space.prev": () => cycleSpace(-1),
    "pane.splitRight": () => splitByKey("right"),
    "pane.splitDown": () => splitByKey("down"),
    "pane.joinCard": () => {
      const id = shownTabId();
      if (id != null && hasCards()) void joinWithNeighbour(id);
    },
    "pane.focusNext": () => cyclePane(true),
    "pane.focusPrev": () => cyclePane(false),
    "pane.swapLeft": () => swap("left"),
    "pane.swapRight": () => swap("right"),
    "pane.swapUp": () => swap("up"),
    "pane.swapDown": () => swap("down"),
    "sidebar.toggle": sidebar.toggle,
    "pane.source": () => sidebar.cycleView("source-control"),
    "explorer.focus": sidebar.toggleExplorerFocus,
    "explorer.search": () => {
      sidebar.openView("explorer");
      const focus = refs.explorerSearch ?? refs.explorer?.focusSearch;
      if (!focus) refs.pendingSearch = true;
      else
        requestAnimationFrame(() => {
          if (sidebar.view() === "explorer" && !sidebar.collapsed()) focus();
        });
    },
    "explorer.toggleHidden": () => {
      sidebar.openView("explorer");
      void commands
        .settingsUpdate({ showHidden: !prefs?.value?.showHidden }, null)
        .catch(reportError);
    },
    "settings.open": () => settings(),
    "search.focus": () => {
      const editor = paneRuntime.editor();
      if (editor?.openSearch) editor.openSearch();
      else refs.focusSearch?.();
    },
    "view.zoomIn": () => zoom(0.1),
    "view.zoomOut": () => zoom(-0.1),
    "view.zoomReset": () => zoom(0),
    "view.zenMode": () => setZen((v) => !v),
    "commandPalette.open": () => setPalette("commands"),
    "commandPalette.files": () => setPalette("files"),
    "commandPalette.content": () => setPalette("content"),
    "agent.focusAttention": () => {
      const id = summary?.value?.nextWaiting;
      const agent = id != null ? entities?.value?.[id] : undefined;
      if (agent?.tabId != null && agent.leafId != null)
        activateAgent(agent.tabId, agent.leafId);
    },
  };
  const runtimeHandlers = createMemo<ShortcutHandlers>(() => {
    const terminal = paneRuntime.terminal();
    const editor = paneRuntime.editor();
    return {
      "terminal.clear": terminal?.clear && (() => terminal.clear?.()),
      "terminal.scrollToBottom":
        terminal?.scrollToBottom && (() => terminal.scrollToBottom?.()),
      "terminal.historyPrev":
        terminal?.writeShellKey &&
        (() =>
          terminal.writeShellKey?.(SHELL_KEYS["terminal.historyPrev"].data)),
      "terminal.historyNext":
        terminal?.writeShellKey &&
        (() =>
          terminal.writeShellKey?.(SHELL_KEYS["terminal.historyNext"].data)),
      "blocks.prev":
        terminal?.navigateBlocks && (() => terminal.navigateBlocks?.(-1)),
      "blocks.next":
        terminal?.navigateBlocks && (() => terminal.navigateBlocks?.(1)),
      "editor.undo": editor?.undo && (() => editor.undo?.()),
      "editor.redo": editor?.redo && (() => editor.redo?.()),
      "editor.save":
        editor?.save &&
        (() => {
          void runPaneAction(() => editor.save?.());
        }),
      "editor.codeComplete":
        editor?.codeComplete && (() => editor.codeComplete?.()),
    };
  });
  const handlers = createMemo(() => ({
    ...shellHandlers,
    "agents.togglePanel": agentsContext() ? openChat : undefined,
    ...runtimeHandlers(),
  }));
  const overrides = () => prefs?.value?.shortcuts;
  const shortcut = (id: keyof ShortcutHandlers) =>
    shortcutLabel(id, overrides());
  installShortcuts({
    handlers,
    user: overrides,
    isDisabled: (id, e) =>
      !!close.pending() ||
      (Object.hasOwn(runtimeHandlers(), id) && !runtimeHandlers()[id]) ||
      shellShortcutDisabled(id, e, { activeTab: active() }),
  });
  return {
    shortcut,
    remoteSettings,
    handlers,
    settings,
  };
}

export type AppShortcuts = AppTabs & ReturnType<typeof createAppShortcuts>;
