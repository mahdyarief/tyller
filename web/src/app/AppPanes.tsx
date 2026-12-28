import type { AppAgentActions } from "@/app/appAgentActions";
import { reportError } from "@/app/close";
import type { Tab_Serialize } from "@/core/commands";
import { KEY_SEP } from "@/core/platform";
import { WorkspaceInputBar } from "@/features/input-bar";
import {
  PaneContent,
  PaneTree,
  cardStyle,
  FULL,
  MAX_CARDS,
  WorkspaceCards,
} from "@/features/panes";
import type { SidebarView } from "@/features/sidebar";
import { type groupStrip, TabBar } from "@/features/tabs";
import { createEffect, createMemo, createSignal, For, Loading, lazy, Show } from "solid-js";

const DiagramPanel = lazy(() => import("@/features/diagram/DiagramPanel"));

const MindMapPanel = lazy(() => import("@/features/markdown/MindMapPanel"));

const WorkspaceAgents = lazy(() => import("@/features/sidebar/WorkspaceAgents"));

const DesktopTabsPanel = lazy(() => import("@/features/web-remote/panels"), {
  export: "DesktopTabsPanel",
});

const ProblemsPanel = lazy(() => import("@/features/web-remote/panels"), {
  export: "ProblemsPanel",
});

/** The sidebar, the tab bars and the area with the panes. */
export function createAppPanes(app: AppAgentActions) {
  const {
    meta,
    environment,
    setDrawer,
    openFile,
    space,
    entities,
    scopedTabs,
    sidebarBoard,
    launchAgents,
    remote,
    remoteTabs,
    activateAgent,
    openPaletteFile,
    windowLabel,
    drawer,
    drawerMode,
    sidebar,
    remotePathDrop,
    terminalFeature,
    registerExplorerSearch,
    registry,
    openMainTab,
    cards,
    splitOrOpen,
    useCardOf,
    joinCard,
    hasCards,
    joinWithNeighbour,
    placeTab,
    usefulDrop,
    dropAt,
    setCardDrop,
    splitTab,
    focusTab,
    frontOf,
    paneRuntime,
    workspace,
    requestClose,
    openable,
    root,
    shortcut,
    setDialog,
    agentLaunchDialog,
    openGitHistory,
    shells,
    native,
    prefs,
    remotePrefs,
    open,
    panels,
    shownTabId,
    visible,
    cardDrop,
    openBeside,
    resizeCards,
    shownView,
    setBarSlot,
    blockTab,
    active,
    cwd,
    home,
    repo,
    RemoteBlockPrompt,
    activeTerminal,
    refs,
  } = app;
  // Keep the host tab as the PTY owner. Mount a single pane for its leaf.
  const [embedded, setEmbedded] = createSignal<number>();
  function embedTerminal(id: number) {
    setEmbedded(id);
    return () => setEmbedded(current => current === id ? undefined : current);
  }
  const strip = <T extends { id: number }>(tabs: readonly T[]) =>
    embedded() == null ? tabs : tabs.filter(tab => tab.id !== embedded());
  function coordinatorTerminal(id: number, visible: () => boolean) {
    return <Show when={panels().find(tab => tab.id === id && tab.kind === "terminal" && embedded() === id)}>
      {tab => <PaneTree tab={tab()} visible={visible()} current={visible()} single
        registry={registry} runtime={paneRuntime} onError={reportError}
        onVisibleLeavesChanged={(key, leaves) => app.visible.set(key, leaves)} />}
    </Show>;
  }
  const renderFilePanel = (FilePanel: typeof DiagramPanel) => (
    <Loading>
      <Show when={meta()?.id} keyed>
        {(_spaceId) => (
          <FilePanel
            root={meta()?.root ?? ""}
            workspace={environment() ?? null}
            onOpen={(path) => {
              setDrawer(false);
              openFile(path, true);
            }}
          />
        )}
      </Show>
    </Loading>
  );
  const renderSidebarView = (view: SidebarView) => view === "diagrams" ? (
    renderFilePanel(DiagramPanel)
  ) : view === "mind-maps" ? (
    renderFilePanel(MindMapPanel)
  ) : view === "agents" ? (
    <Loading>
      <WorkspaceAgents
        spaceId={meta()?.id ?? ""}
        name={meta()?.name ?? ""}
        tabs={space()?.tabs ?? []}
        entities={entities?.value}
        remoteTabs={scopedTabs?.snapshot()?.tabs}
        activeTab={space()?.activeTabId}
        local={environment()?.kind === "local"}
        workers={sidebarBoard()}
        launch={() => {
          setDrawer(false);
          launchAgents();
        }}
        open={(id, leaf) => {
          setDrawer(false);
          if (remote) remoteTabs?.focusTab(id);
          else if (leaf != null) activateAgent(id, leaf);
        }}
      />
    </Loading>
  ) : (
    <div tabindex={-1} class="h-full min-h-0 tyller-panel-in">
      <Show
        when={view === "explorer" || view === "source-control"}
        fallback={
          <Loading>
            <Show
              when={view === "desktop" && remote}
              fallback={
                <ProblemsPanel
                  onOpenAt={(path, line) => {
                    setDrawer(false);
                    void openPaletteFile(path, line).catch(reportError);
                  }}
                />
              }
            >
              <DesktopTabsPanel
                activeSpaceId={meta()?.id ?? "default"}
                myLabel={windowLabel}
                localTerminalTabs={(space()?.tabs ?? [])
                  .filter((tab) => tab.kind === "terminal")
                  .map((tab) => ({ id: tab.id, title: tab.title, spaceId: meta()?.id }))}
                tabsSnapshot={scopedTabs ?? undefined}
              />
            </Show>
          </Loading>
        }
      >
        <PaneContent
          content={
            view === "explorer"
              ? {
                  kind: view,
                  visible: drawer() || (!drawerMode() && !sidebar.collapsed()),
                  pathDrop: remote
                    ? remotePathDrop()
                    : terminalFeature?.pathDrop,
                  registerSearch: registerExplorerSearch,
                }
              : {
                  kind: "source-control",
                  visible: drawer() || (!drawerMode() && !sidebar.collapsed()),
                }
          }
          registry={registry}
        />
      </Show>
    </div>
  );
  /** A split terminal draws its own frames, so it needs less room around it. */
  const paneInset = (tab: Tab_Serialize) =>
    tab.kind === "terminal" &&
    (tab.tree.kind === "split" && !drawerMode() ? "p-1" : "px-3 pt-2 pb-2");
  const tabBar = (view: {
    tabs: () => readonly Tab_Serialize[];
    active: () => number | null;
    compact: () => boolean;
    /** Set for the strip of main tabs; without it, the row of a card. */
    groups?: () => ReturnType<typeof groupStrip>;
  }) => (
    <TabBar
      tabs={strip(view.tabs())}
      groups={embedded() == null ? view.groups?.() : view.groups?.().filter(group => group.activeTabId !== embedded())}
      onNewGroup={openMainTab}
      activeId={view.active()}
      cards={
        !view.groups
          ? {
              get many() {
                return cards.many();
              },
              get total() {
                return space()?.tabs.length ?? 0;
              },
              get canSplit() {
                return (
                  !drawerMode() &&
                  (cards.layout()?.cards.length ?? 0) < MAX_CARDS
                );
              },
              split: (id, edge) => void splitOrOpen(id, edge),
              use: () => useCardOf(view.active()),
              toNextCard: (id) => {
                const all = cards.layout()?.cards ?? [];
                const at = all.findIndex((c) => c.tabs.includes(id));
                void joinCard(id, all[(at + 1) % all.length]);
              },
              get join() {
                return drawerMode() && hasCards()
                  ? (id: number) => void joinWithNeighbour(id)
                  : undefined;
              },
              place: (id, target, edge) => void placeTab(id, target, edge),
              dragOver: (id, point) => {
                const drop = point && usefulDrop(id, dropAt(point));
                setCardDrop(drop);
                return drop !== undefined;
              },
              dropAt: (id, point) => {
                const at = dropAt(point);
                const drop = usefulDrop(id, at);
                if (!drop) return at !== undefined;
                if (drop.edge === "center")
                  void joinCard(id, cards.cardOf(drop.card));
                else {
                  const own = cards.cardOf(id);
                  const target = own?.tabs.includes(drop.card)
                    ? undefined
                    : drop.card;
                  void splitTab(id, drop.edge, target).then(
                    (ok) => ok && focusTab(id),
                  );
                }
                return true;
              },
            }
          : undefined
      }
      onSelectTab={(id) => {
        const tab = view.groups ? frontOf(id) : id;
        const inView = !!cards.rect(tab);
        focusTab(tab);
        if (inView) paneRuntime.focusTab(tab);
      }}
      spaceId={meta()?.id ?? null}
      spaces={workspace()?.spaces ?? []}
      agents={entities?.value}
      compact={view.compact()}
      onClose={requestClose}
      onNewTab={(mode) => remoteTabs?.newTab(mode)}
      onFocusTab={(tabId) => {
        remoteTabs?.focusTab(tabId);
        setDrawer(false);
      }}
      terminalCwd={openable(root())}
      shortcut={(id) => shortcut(id).split(" ").join(KEY_SEP)}
      onNewEditor={() => setDialog({ kind: "editor" })}
      onLaunchAgents={launchAgents}
      onOpenNewTabMenu={() => {
        if (agentLaunchDialog()?.anchor) setDialog(null);
      }}
      onNewGitGraph={() => void openGitHistory().catch(reportError)}
      shells={shells()}
      terminalShell={native ? prefs?.value?.terminalShell : remotePrefs?.value?.terminalShell}
      spaceEnv={meta()?.env}
      onPickShell={
        remote
          ? (shell) => remoteTabs?.newTab("terminal", shell)
          : (shell) =>
              open({
                kind: "terminal",
                cwd: root(),
                blocks: false,
                private: false,
                shell,
              })
      }
    />
  );
  const paneChildren = () => (
    <div class="h-full min-h-0">
      <div
        class={[
          "flex h-full min-h-0 flex-col",
          drawerMode() && "tyller-pane",
        ]}
      >
        <div
          ref={(element) => {
            refs.surface = element;
          }}
          data-terminal-stack=""
          data-cards={drawerMode() ? "phone" : ""}
          class="relative min-h-0 flex-1"
        >
          <div
            data-terminal-area=""
            aria-hidden="true"
            class={[
              "zoom-exempt pointer-events-none absolute inset-0 overflow-hidden",
              embedded() == null && !panels().some(
                (tab) => tab.kind === "terminal" && cards.rect(tab.id),
              ) && "opacity-0",
            ]}
          />
          <For each={strip(panels())} keyed={(tab) => tab.id}>
            {(tab) => (
              <Show
                when={
                  !tab().cold ||
                  // The host's own window decides `cold`, not what this page showed.
                  (remote && tab().kind === "terminal") ||
                  !!cards.rect(tab().id)
                }
              >
                <div
                  data-active-panel={String(tab().id === shownTabId())}
                  hidden={!cards.rect(tab().id)}
                  style={cardStyle(cards.rect(tab().id) ?? FULL)}
                  class={["card-content absolute", paneInset(tab())]}
                  ref={(element) => {
                    // Capture: a terminal keeps its own pointer events.
                    element.addEventListener(
                      "pointerdown",
                      () => {
                        if (tab().id !== shownTabId()) focusTab(tab().id);
                      },
                      true,
                    );
                  }}
                >
                  <PaneTree
                    tab={tab()}
                    visible={!!cards.rect(tab().id)}
                    current={tab().id === shownTabId()}
                    single={drawerMode()}
                    registry={registry}
                    runtime={paneRuntime}
                    onError={reportError}
                    onVisibleLeavesChanged={(id, leaves) => {
                      visible.set(id, leaves);
                    }}
                  />
                </div>
              </Show>
            )}
          </For>
          <WorkspaceCards
            model={cards}
            active={shownTabId() ?? undefined}
            drop={cardDrop()}
            focus={focusTab}
            split={
              drawerMode()
                ? undefined
                : (id, edge) => void openBeside(id, edge)
            }
            join={
              drawerMode() ? undefined : (id) => void joinWithNeighbour(id)
            }
            resize={resizeCards}
          >
            {(card) =>
              tabBar({
                tabs: () => {
                  const ids = card().tabs;
                  return (shownView()?.tabs ?? []).filter((tab) =>
                    ids.includes(tab.id),
                  );
                },
                active: () => card().activeTabId,
                compact: drawerMode,
              })
            }
          </WorkspaceCards>
        </div>
        <div ref={setBarSlot} class="contents" />
        <WorkspaceInputBar
          native={native}
          block={blockTab()}
          terminal={active()?.kind === "terminal"}
          cwd={cwd()}
          home={home()}
          branch={repo()?.branch}
          prompt={
            remote ? RemoteBlockPrompt : terminalFeature?.Prompt
          }
          leafId={activeTerminal()?.activeLeafId}
          ptyId={paneRuntime.terminal()?.ptyId}
        />
      </div>
    </div>
  );
  const spaceId = createMemo(() => meta()?.id);
  createEffect(
    spaceId,
    () => {
      setDrawer(false);
    },
  );
  return {
    embedTerminal,
    coordinatorTerminal,
    tabBar,
    paneChildren,
    renderSidebarView,
  };
}

export type AppPanes = AppAgentActions & ReturnType<typeof createAppPanes>;
