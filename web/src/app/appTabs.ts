import type { AppFolders } from "@/app/appFolders";
import { createTabSwitcher } from "@/app/TabSwitcher";
import { commands, type Tab_Serialize } from "@/core/commands";
import { editorRegistry } from "@/features/editor";
import { keepExplorerSpaces } from "@/features/explorer/lib/places";
import {
  capturePaneBounds,
  createEditorOpener,
  createCardLayout,
  mainTabCards,
} from "@/features/panes";
import { previewRegistry } from "@/features/preview";
import { createEffect, createMemo, createSignal, lazy } from "solid-js";

/** The tabs on screen: which are mounted, in front, and what draws them. */
export function createAppTabs(app: AppFolders) {
  const {
    meta,
    viewRoot,
    environmentKey,
    workspace,
    remote,
    space,
    heldSpaces,
    heldSpace,
    drawerMode,
    explorerRoot,
    environment,
    active,
    paneRuntime,
    cwd,
    props,
    onDevServer,
    close,
    workerEnd,
    openTask,
    native,
    remoteTabs,
    act,
    pane,
    refs,
    later,
  } = app;
  const explorerKey = createMemo(() => {
    const id = meta()?.id;
    // Not the path: a new one must not rebuild the explorer.
    return id && viewRoot() ? `${id}|${environmentKey() ?? ""}` : null;
  });
  createEffect(
    () => new Set(workspace()?.spaces.map((s) => s.id)),
    keepExplorerSpaces,
  );
  const editorSpaces = createMemo(
    () =>
      new Map(
        (workspace()?.openEditors ?? []).map(
          ({ spaceId, tab }) => [tab.id, spaceId] as const,
        ),
      ),
  );
  // /app/ keeps the terminals of a Space it leaves mounted, so a return shows
  // them at once; RemoteTerminalView limits how many stay drawn.
  type OwnedTerminal = {
    spaceId: string;
    tab: Tab_Serialize;
    shown: boolean;
    /** Not visited: only there to be drawn ahead. */
    ahead?: boolean;
  };
  // `space()` follows `meta()` one effect later; this changes together with it.
  const [viewedSpace, setViewedSpace] = createSignal<string>();
  createEffect(
    () => meta()?.id,
    (id) => {
      setViewedSpace(id);
    },
  );
  const remoteTerminals = createMemo<OwnedTerminal[]>((previous = []) => {
    if (!remote) return [];
    const id = viewedSpace();
    const view = space();
    const known = new Set(workspace()?.spaces.map((s) => s.id));
    // A tab can also have moved here from a Space left earlier.
    const here = new Set(view?.tabs.map((tab) => tab.id));
    const kept = previous.filter(
      (entry) =>
        !entry.ahead &&
        known.has(entry.spaceId) &&
        !here.has(entry.tab.id) &&
        !(view && entry.spaceId === id),
    );
    // The terminal each other Space shows first.
    const ids = new Set([...here, ...kept.map((entry) => entry.tab.id)]);
    for (const spaceId of heldSpaces()) {
      if ((spaceId === id && view) || !known.has(spaceId)) continue;
      const first = heldSpace(spaceId);
      const tab = first?.tabs.find((tab) => tab.id === first.activeTabId);
      if (tab?.kind !== "terminal" || ids.has(tab.id)) continue;
      kept.push({ spaceId, tab, shown: true, ahead: true });
    }
    if (!view || !id) return kept;
    return [
      ...kept,
      ...view.tabs
        .filter((tab) => tab.kind === "terminal")
        .map((tab) => ({ spaceId: id, tab, shown: tab.id === view.activeTabId })),
    ];
  });
  // Until a Space entered again has sent its tabs, its last terminal shows.
  const shownTabId = createMemo(
    () =>
      space()?.activeTabId ??
      remoteTerminals().find((t) => t.shown && t.spaceId === viewedSpace())?.tab
        .id,
  );
  later.shownTabId = shownTabId;
  // Each page has its own tab in front, but the host remembers one sub tab per
  // main tab, the desktop's. So a page keeps the ones it showed itself.
  let shownBefore: number[] = [];
  createEffect(
    () => shownTabId(),
    (id) => {
      if (id != null) shownBefore = [id, ...shownBefore.filter((old) => old !== id)];
    },
  );
  /** The sub tab that comes up with the main tab of `id`. */
  const frontOf = (id: number) => {
    const own = space()?.tabGroups?.find((g) => g.tabs.includes(id));
    return (remote && shownBefore.find((tab) => own?.tabs.includes(tab))) || id;
  };
  const panels = createMemo(() => {
    const tabs = space()?.tabs ?? [];
    const currentIds = new Set(tabs.map((tab) => tab.id));
    return [
      ...tabs,
      ...remoteTerminals()
        .filter(({ tab }) => !currentIds.has(tab.id))
        .map(({ tab }) => tab),
      ...(workspace()?.openEditors ?? [])
        .filter(({ tab }) => !currentIds.has(tab.id))
        .map(({ tab }) => tab),
    ];
  });
  later.panels = panels;
  // Until a Space entered again has sent its tabs, the ones it had show.
  const shownView = () => space() ?? heldSpace(viewedSpace() ?? "");
  later.shownView = shownView;
  const cards = createCardLayout(
    () => {
      const id = shownTabId();
      if (id == null) return;
      return mainTabCards(shownView()?.tabGroups, id, drawerMode());
    },
    () => shownTabId() ?? undefined,
  );
  later.cards = cards;
  const openEditor = createEditorOpener({
    spaceId: () => meta()?.id,
    root: explorerRoot,
    env: environment,
    active,
    editor: paneRuntime.editor,
  });
  const previews = previewRegistry({
    spaceId: () => meta()?.id,
    workspace: environment,
    root: () => {
      const terminal = space()?.tabs.find(
        (tab) => tab.kind === "terminal" && tab.cwd,
      );
      return cwd() ?? (terminal?.kind === "terminal" ? terminal.cwd : null);
    },
  });
  async function openPaletteFile(
    path: string,
    line?: number,
    column?: number,
    side?: boolean,
  ) {
    if (side) {
      await later.openFileToSide(path, line);
      return;
    }
    if (line !== undefined) return openEditor(path, line, column);
    const paletteRoot = explorerRoot();
    const env = environment();
    const tabId = await previews.openFile(path);
    if (tabId != null && paletteRoot && env)
      await commands.paletteRecordRecentFile(paletteRoot, path, env);
  }
  const [remotePathDrop, setRemotePathDrop] = createSignal<
    ReturnType<typeof import("@/web/terminal/remoteFileDrop").createRemoteTerminalFileDrop> | undefined
  >(undefined);
  if (remote) {
    void import("@/web/terminal/remoteFileDrop").then((mod) => {
      setRemotePathDrop(mod.createRemoteTerminalFileDrop());
    });
  }
  const RemoteBlockPrompt = remote
    ? lazy(() => import("@/features/terminal/BlockPrompt"))
    : undefined;
  const terminalFeature = props.terminals?.({
    space,
    spaceId: () => meta()?.id,
    environment,
    onDevServer,
    close: close.request,
    beginEditorNavigation: paneRuntime.beginEditorNavigation,
    workerEnd,
    onOpenTask: openTask,
  });
  later.terminalFeature = terminalFeature;
  if (native && terminalFeature) {
    let previous = new Set<number>();
    createEffect(
      () => workspace()?.panes?.map((p) => p.leafId),
      (ids) => {
        const live = new Set(ids);
        const released = [...previous].filter((id) => !live.has(id));
        if (released.length) terminalFeature.dispose(released);
        previous = live;
      },
    );
  }
  const editorViews = editorRegistry({
    spaceFor: (tabId) => {
      const id = editorSpaces().get(tabId);
      return id ? workspace()?.spaces.find((space) => space.id === id) : meta();
    },
    isActive: (tabId) => tabId === space()?.activeTabId,
    open: openEditor,
    close: (tabId) => void close.request({ kind: "tab", tabId }),
  });
  const switcher = createTabSwitcher(space, (tabId) =>
    remote && remoteTabs
      ? remoteTabs.focusTab(tabId)
      : act({ kind: "focusTab", tabId }),
  );
  const activeSurface = () =>
    refs.surface.querySelector<HTMLElement>('[data-active-panel="true"]');
  function swap(direction: "left" | "right" | "up" | "down") {
    const panel = activeSurface();
    pane({
      kind: "swap",
      direction,
      bounds: panel ? capturePaneBounds(panel) : null,
    });
  }
  return {
    cards,
    switcher,
    shownTabId,
    swap,
    previews,
    remoteTerminals,
    explorerKey,
    editorViews,
    terminalFeature,
    openPaletteFile,
    remotePathDrop,
    frontOf,
    panels,
    shownView,
    RemoteBlockPrompt,
  };
}

export type AppTabs = AppFolders & ReturnType<typeof createAppTabs>;
