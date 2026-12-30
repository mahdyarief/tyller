import { createAppClosePrompts } from "@/app/AppClosePrompts";
import { createAppOverlays } from "@/app/AppOverlays";
import { createAppPanes } from "@/app/AppPanes";
import { createAppStatusBar } from "@/app/AppStatusBar";
import { createAppViews } from "@/app/AppViews";
import { createAppAgentActions } from "@/app/appAgentActions";
import { createAppAgents } from "@/app/appAgents";
import { type AppProps, createAppBase } from "@/app/appBase";
import { createAppCards } from "@/app/appCards";
import { createAppFiles } from "@/app/appFiles";
import { createAppFolders } from "@/app/appFolders";
import { createAppPlaces } from "@/app/appPlaces";
import { createAppShortcuts } from "@/app/appShortcuts";
import { createAppState } from "@/app/appState";
import { createAppTabs } from "@/app/appTabs";
import { createAppWorkers } from "@/app/appWorkers";
import { reportError } from "@/app/close";
import { commands } from "@/core/commands";
import { pathBasename } from "@/core/pathParent";
import { IS_WINDOWS, KEY_SEP } from "@/core/platform";
import { createUsageSource, type UsageRequest } from "@/features/agents/usage/usageSource";
import {
  diagnosticsByPath,
  problemCount,
} from "@/features/editor/lib/diagnosticsStore";
import { Header } from "@/features/header";
import { LspProvider } from "@/features/lsp";
import { isCoordinator, OpenCoordinator } from "@/features/orchestration/coordinatorTab";
import { Sidebar } from "@/features/sidebar";
import { SpaceSwitcher } from "@/features/spaces";
import { groupStrip } from "@/features/tabs";
import { createCoordinatorTab } from "./coordinatorTab";
import "@/features/orchestration/panel-controls.css";
import AgentsButton from "@/features/orchestration/AgentsButton";
import WaitingSpaces from "@/features/orchestration/WaitingSpaces";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { KanbanIcon } from "@hugeicons/core-free-icons";
import { Portal } from "@solidjs/web";
import { invoke } from "@tauri-apps/api/core";
import {
  type Accessor,
  createSignal,
  For,
  Loading,
  lazy,
  onCleanup,
  Show,
  untrack,
} from "solid-js";

const WorkerPanel = lazy(() => import("@/features/orchestration/WorkerPanel"));

const ApprovalBar = lazy(() => import("@/features/orchestration/ApprovalBar"));

const UsagePanel = lazy(() => import("@/features/agents/usage/UsagePanel"));

const RemoteDrawer = lazy(() => import("@/features/web-remote/panels"), {
  export: "RemoteDrawer",
});

const PANEL_COLUMN_QUERY = "(min-width: 1100px)";

function usePanelColumn(): Accessor<boolean> {
  if (typeof matchMedia !== "function") return () => false;
  const list = matchMedia(PANEL_COLUMN_QUERY);
  const [matches, setMatches] = createSignal(list.matches);
  const onChange = (event: MediaQueryListEvent) => setMatches(event.matches);
  list.addEventListener?.("change", onChange);
  onCleanup(() => list.removeEventListener?.("change", onChange));
  return matches;
}

export function App(props: AppProps) {
  // In this order: each part reads the ones above it, and effects run in turn.
  const base = createAppBase(props);
  const withWorkers = { ...base, ...createAppWorkers(base) };
  const withCards = { ...withWorkers, ...createAppCards(withWorkers) };
  const withState = { ...withCards, ...createAppState(withCards) };
  const withPlaces = { ...withState, ...createAppPlaces(withState) };
  const withFolders = { ...withPlaces, ...createAppFolders(withPlaces) };
  const withTabs = { ...withFolders, ...createAppTabs(withFolders) };
  const withShortcuts = { ...withTabs, ...createAppShortcuts(withTabs, () => openChat()) };
  const withFiles = { ...withShortcuts, ...createAppFiles(withShortcuts) };
  const withViews = { ...withFiles, ...createAppViews(withFiles) };
  const withAgents = { ...withViews, ...createAppAgents(withViews) };
  const withAgentActions = {
    ...withAgents,
    ...createAppAgentActions(withAgents),
  };
  const app = { ...withAgentActions, ...createAppPanes(withAgentActions) };

  const AppOverlays = createAppOverlays(app);
  const AppClosePrompts = createAppClosePrompts(app);
  const {
    panelKind,
    panelContext,
    agentsContext,
    drawerMode,
    panelBarSlot,
    barSlot,
    barKeys,
    askingSpaces,
    shownBar,
    closePanel,
    focusTab,
    insert,
    noteApprovalHold,
    localSpace,
    meta,
    act,
    openFile,
    rulesPlace,
    openTabToType,
    setApprovalMode,
    openRun,
    remote,
    zen,
    setDrawer,
    sidebar,
    setPalette,
    settings,
    activateAgent,
    decisions,
    summary,
    entities,
    paneRuntime,
    shortcut,
    toggleAgentsPanel,
    workersRequest,
    overview,
    setOverview,
    workspace,
    windowLabel,
    space,
    root,
    requestClose,
    tabBar,
    paneChildren,
    drawer,
    repo,
    renderSidebarView,
    setPanelBarSlot,
    setWaitingSpaces,
    native,
    prefs,
    remotePrefs,
    environment,
    refs,
  } = app;
  const requestUsage: UsageRequest = (spaceId, action, change) =>
    invoke("agent_usage_snapshot", { request: { spaceId, action, change } });
  const usage = createUsageSource(
    () =>
      (native || remote) && (panelKind() === "usage" || (!zen() && localSpace()))
        ? panelContext()?.spaceId
        : undefined,
    requestUsage,
    () => panelKind() === "usage",
  );
  const AppStatusBar = createAppStatusBar(app, usage);
  const panelColumn = usePanelColumn();
  const panelOpen = () =>
    panelKind() === "agents"
      ? !!agentsContext()
      : panelKind() === "usage" && !!panelContext();
  /** The open panel lies over the terminal and what is below it. */
  const panelCovers = () => panelOpen() && (drawerMode() || !panelColumn());
  // One bar that moves with its state: below the terminal, or at the foot of
  // a panel that would cover it there.
  const barPlace = () => (panelCovers() ? panelBarSlot() : undefined) ?? barSlot();
  const approvalBar = () => (
    <Show when={barKeys().length > 0 && barPlace()}>
      <Portal mount={barPlace()}>
        <For each={barKeys()}>
          {(key) => {
            const context = askingSpaces().find((space) => space.key === key);
            if (!context) return null;
            const elsewhere = () =>
              context.spaceId !== panelContext()?.spaceId;
            return (
              <div class={shownBar() === key ? "contents" : "hidden"}>
                <div class="agents-ui contents">
                  <Loading>
                    <ApprovalBar
                      elsewhere={elsewhere()}
                      spaceId={context.spaceId}
                      name={context.name}
                      key={context.key}
                      enabled={context.enabled}
                      activationEpoch={context.activationEpoch}
                      bootId={context.bootId}
                      send={workersRequest}
                      focus={(tabId) => {
                        if (panelCovers()) closePanel(); // it would hide the tab
                        if (!elsewhere()) return focusTab(tabId);
                        void commands
                          .workspaceCommand({
                            kind: "switchSpace",
                            spaceId: context.spaceId,
                          })
                          .then(() => focusTab(tabId))
                          .catch(reportError);
                      }}
                      insert={(tabId, text) => void insert(tabId, text)}
                      onHold={noteApprovalHold}
                    />
                  </Loading>
                </div>
              </div>
            );
          }}
        </For>
      </Portal>
    </Show>
  );
  const { openChat, focusRequest } = createCoordinatorTab(app, panelCovers);
  const workerView = (current: NonNullable<ReturnType<typeof panelContext>>, chat = false, focused = () => 0) => (
    <div class="agents-ui contents">
      <Loading>
        <WorkerPanel
          snapshot={chat ? undefined : app.workerSnapshot()}
          name={current.name}
          spaceId={current.spaceId}
          key={current.key}
          activationEpoch={current.activationEpoch}
          bootId={current.bootId}
          worktreeRoot={localSpace() ? meta()?.root ?? undefined : undefined}
          onOpenWorktree={(path)=>
            act({
              kind: "createSpace",
              root: path,
              name: pathBasename(path, IS_WINDOWS) || "Worktree",
              env: { kind: "local" },
            })
          }
          onOpenFile={(path) => {
            if (chat && path.endsWith(".mm.md") && window.innerWidth >= 900)
              void app.openFileToSide(path).catch(reportError);
            else openFile(path, true);
          }}
          rules={rulesPlace()}
          send={workersRequest}
          focus={(tabId) => void openTabToType(tabId)}
          insert={(tabId, text) => void insert(tabId, text)}
          setApprovalMode={setApprovalMode}
          close={closePanel}
          openRun={openRun()}
          openChatTask={current.enabled ? app.openChatTask : undefined}
          barInPanel={!chat && panelCovers()}
          chat={chat}
          focused={focused()}
          openChat={openChat}
          openBoard={current.enabled ? () => app.setBoard({ spaceId: current.spaceId }) : undefined}
          enabled={current.enabled}
          toggleTasks={current.enabled ? toggleAgentsPanel : undefined}
        />
      </Loading>
    </div>
  );
  const Preview = app.registry.preview ?? app.previews.registry.preview;
  app.registry.preview = (pane) => (
    <Show when={isCoordinator(pane.tab)} fallback={<Preview {...pane} />}>
      <Show keyed when={panelContext()?.key}>
        {(_key: string) => {
          const context = untrack(panelContext);
          return context && workerView(context, true, () =>
            pane.visible && space()?.activeTabId === pane.tab.id && !panelCovers() ? focusRequest() : 0);
        }}
      </Show>
    </Show>
  );
  const panelView = () => {
    const kind = panelKind();
    const context = panelContext();
    if (!kind || !context) return null;
    return (
      <Show keyed when={`${kind}:${context.key}`}>
        {(_key: string) => {
          const current = panelContext();
          if (!current) return null;
          if (kind === "agents") return workerView(current);
          const spaceId = meta()?.id;
          if (!spaceId) return null;
          return (
            <Loading>
              <div class="agents-ui contents">
                <UsagePanel
                  spaceId={spaceId}
                  remote={remote}
                  close={closePanel}
                  request={requestUsage}
                  source={usage}
                  openTab={(tabId) => {
                    if (panelCovers()) closePanel(); // it would hide the tab
                    void openTabToType(tabId);
                  }}
                />
              </div>
            </Loading>
          );
        }}
      </Show>
    );
  };
  const shell = () => (
    <div class="relative flex h-dvh flex-col overflow-hidden bg-frame text-foreground">
      <Show when={!zen()}>
        <Header
          sidebarOpen={drawerMode() ? drawer() : !sidebar.collapsed()}
          onToggleSidebar={() =>
            drawerMode() ? setDrawer((open) => !open) : sidebar.toggle()
          }
          onOpenCommandPalette={() => setPalette("commands")}
          onOpenSettings={() => settings()}
          onActivateAgent={activateAgent}
          webDecisions={remote ? decisions?.value ?? [] : undefined}
          agents={summary?.value}
          agentEntities={Object.values(entities?.value ?? {})}
          searchTarget={paneRuntime.search()}
          searchShortcut={shortcut("search.focus").split(" ").join(KEY_SEP)}
          registerSearchFocus={(fn) => {
            refs.focusSearch = fn;
          }}
          agentsButton={(compact) => (
            <>
            <Show when={app.boardSpaces().length}>
              <Button variant="ghost" size="icon" title="Board" aria-label="Board"
                class="text-koma-dim hover:bg-koma-hover hover:text-koma-fg"
                onClick={() => app.setBoard({})}>
                <Icon icon={KanbanIcon} size={15} strokeWidth={1.75} />
              </Button>
            </Show>
            {/* A phone has room for both only without the visible label. */}
            <span class="contents max-sm:[&_button>span:nth-of-type(2)]:hidden">
            <Show when={agentsContext()}>
              {(context) => (
                <AgentsButton
                  compact={compact}
                  open={isCoordinator(app.active())}
                  on={context().enabled}
                  key={context().key}
                  spaceId={context().spaceId}
                  activationEpoch={context().activationEpoch}
                  bootId={context().bootId}
                  toggle={openChat}
                  send={(request) =>
                    workersRequest<{ waiting?: number }>(request)
                  }
                />
              )}
            </Show>
            </span>
            </>
          )}
          spaceSwitcher={
            <SpaceSwitcher
              open={overview()}
              onOpenChange={setOverview}
              spaces={workspace()?.spaces ?? []}
              windowLabel={windowLabel}
              activeId={meta()?.id ?? null}
              activeView={space()}
              root={root()}
              agents={entities?.value}
              shortcut={shortcut("space.overview")}
              onClose={requestClose}
            />
          }
          renderTabs={(compact) =>
            tabBar({
              tabs: () => space()?.tabs ?? [],
              groups: () => groupStrip(space()),
              active: () => space()?.activeTabId ?? null,
              compact,
            })
          }
        />
      </Show>
      <main
        class={[
          "zoom-content relative flex min-h-0 flex-1",
          !drawerMode() && "gap-1.5 p-1.5",
        ]}
      >
        <div class="flex min-h-0 min-w-0 flex-1 flex-col">
          <Show
            when={!drawerMode()}
            fallback={
              <>
                {paneChildren()}
                <Loading>
                  <RemoteDrawer
                    open={drawer()}
                    onClose={() => setDrawer(false)}
                    agentsEnabled={sidebar.agentsEnabled()}
                    view={sidebar.view()}
                    onView={(view) => {
                      sidebar.openView(view);
                    }}
                    changedCount={repo()?.changedCount}
                    problemCount={problemCount(diagnosticsByPath())}
                  >
                    {renderSidebarView(sidebar.view())}
                  </RemoteDrawer>
                </Loading>
              </>
            }
          >
            <Sidebar
              controller={sidebar}
              changedCount={repo()?.changedCount}
              problemCount={problemCount(diagnosticsByPath())}
              desktop={remote}
              renderView={renderSidebarView}
            >
              {paneChildren()}
            </Sidebar>
          </Show>
        </div>
        <Show when={panelOpen() && panelColumn() && !drawerMode()}>
          <div
            data-panel-frame="column"
            class="tyller-pane flex w-[360px] shrink-0 flex-col !bg-koma-panel"
          >
            {panelView()}
          </div>
        </Show>
        <Show when={panelCovers()}>
          <div
            data-panel-frame={drawerMode() ? "full" : "overlay"}
            class={[
              "flex flex-col overflow-hidden",
              drawerMode()
                ? "absolute inset-0 z-20 w-full bg-koma-panel"
                : "absolute inset-y-0 right-0 z-20 w-[360px] max-w-full bg-koma-panel",
            ]}
          >
            {panelView()}
            <div
              ref={setPanelBarSlot}
              class="max-h-[60%] shrink-0 overflow-y-auto"
            />
          </div>
        </Show>
        <WaitingSpaces
          spaces={askingSpaces()}
          report={(spaceId, epoch) =>
            setWaitingSpaces((previous) =>
              previous[spaceId] === epoch
                ? previous
                : { ...previous, [spaceId]: epoch },
            )
          }
        />
        {approvalBar()}
      </main>
      <AppStatusBar />
      <AppOverlays />
      <AppClosePrompts />
    </div>
  );
  return (
    <LspProvider
      native={native || remote}
      settings={(native ? prefs?.value : remotePrefs?.value) ?? undefined}
      environment={environment()}
    >
      <OpenCoordinator value={() => agentsContext() && openChat}>{shell()}</OpenCoordinator>
    </LspProvider>
  );
}
