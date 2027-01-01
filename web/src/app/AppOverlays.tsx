import type { AppPanes } from "@/app/AppPanes";
import { runPaneAction } from "@/app/appParts";
import { reportError } from "@/app/close";
import { setWelcomeSeen } from "@/app/welcomeSeen";
import { commands } from "@/core/commands";
import { loadBenchBridge } from "@/features/bench";
import { loadWorkspacePalette } from "@/features/palette";
import { openSshPicker } from "@/features/ssh/connections";
import { loadAgentLauncher } from "@/features/tabs";
import { isRemoteRuntime } from "@/lib/remoteRuntime";
import { Dialog } from "@/ui/dialog";
import { Loading, lazy, Show } from "solid-js";

const TransferToast = lazy(() => import("@/features/web-remote/transfers/TransferToast"), {
  export: "TransferToast",
});

const HostBridge = lazy(() => import("@/features/terminal/lib/HostBridge"), {
  export: "HostBridge",
});

const UpdaterNotice = lazy(() =>
  import("@/features/updater").then((m) => ({ default: m.UpdaterNotice })),
);

// Remote terminal pulls in the adapted ghostty model; keep it out of the
// native startup graph.
const TabSwitcherHud = lazy(() => import("@/app/TabSwitcherHud"));

const Welcome = lazy(() => import("@/app/Welcome"), { export: "Welcome" });

const RemoteSettings = lazy(() => import("@/features/settings"), {
  export: "SettingsWindow",
});

const BrowserFolderPicker = lazy(() => import("@/features/web-remote/panels"), {
  export: "BrowserFolderPicker",
});

const NewFileDialog = lazy(() => import("@/app/NewFileDialog"), {
  export: "NewFileDialog",
});

const SshDialogs = lazy(() => import("@/features/ssh/SshDialogs"), {
  export: "SshDialogs",
});

const LoadingStatus = lazy(() => import("@/ui/loading-status"), { export: "LoadingStatus" });
const AgentLauncher = lazy(loadAgentLauncher, { export: "AgentLauncher" });

const AgentLauncherPopover = lazy(() => import("@/ui/anchored-popover"));

const ResumePalette = lazy(()=>import("@/features/palette/ResumePalette"));

const ImportGraphPanel = lazy(()=>import("@/features/import-graph/ImportGraphPanel"));

const WorkspacePalette = lazy(loadWorkspacePalette);

const TaskBoard = lazy(() => import("@/features/orchestration/board/TaskBoard"));

const BenchBridge = __TYLLER_BENCH__ ? lazy(loadBenchBridge) : null;

/** The notices, dialogs and palettes over the page. */
export function createAppOverlays(app: AppPanes) {
  const {
    native,
    remoteSettings,
    remote,
    switcher,
    space,
    transferState,
    transferNow,
    setTransferState,
    tool,
    meta,
    setTool,
    openFile,
    entities,
    scopedTabs,
    prefs,
    remotePrefs,
    remoteTabs,
    activateAgent,
    act,
    workspaceAvailable,
    palette,
    handlers,
    shortcut,
    settings,
    environment,
    openGitHistory,
    openFolder,
    openFolderAsSpace,
    cwd,
    home,
    workspace,
    switchRemoteSpace,
    active,
    paneRuntime,
    hasCards,
    explorerRoot,
    openPaletteFile,
    launchAgents,
    setWelcomeClosedAt,
    setPalette,
    dialog,
    setDialog,
    agentLaunchDialog,
    root,
    terminalFeature,
    welcome,
    welcomeHost,
    refs,
    board,
    setBoard,
    boardView,
    boardSpaces,
    showSpaceWindow,
    agentsContext,
    workersRequest,
    openChatTask,
  } = app;
  const switchSpace = (spaceId: string) => {
    const target = workspace()?.spaces.find((s) => s.id === spaceId);
    if (!remote && target?.view?.startsWith("space-"))
      void commands.openSpaceWindow(spaceId).catch(reportError);
    else if (remote && remoteTabs) switchRemoteSpace(spaceId);
    else act({ kind: "switchSpace", spaceId });
  };
  const AppOverlays = () => (
    <>
      {native && (
        <Loading>
          <UpdaterNotice />
        </Loading>
      )}
      <Loading>
        <SshDialogs />
      </Loading>
      <Show when={remoteSettings()} keyed>
        {(tab) => (
          <Dialog
            title="Settings"
            hideHeader
            showCloseButton={false}
            class="inset-0 block h-dvh max-h-none max-w-none translate-none overflow-hidden rounded-none p-0 ring-0 sm:max-w-none"
            onDismiss={() => {
              location.hash = "";
            }}
          >
            <Loading>
              <RemoteSettings
                initialTab={tab}
                onClose={() => {
                  location.hash = "";
                }}
              />
            </Loading>
          </Dialog>
        )}
      </Show>
      <Show when={isRemoteRuntime()}>
        <Loading>
          <BrowserFolderPicker />
        </Loading>
      </Show>
      <Show when={!remote}>
        <Loading>
          <HostBridge />
        </Loading>
      </Show>
      <Show when={switcher.state()}>
        <Loading>
          <TabSwitcherHud view={space()} controller={switcher} />
        </Loading>
      </Show>
      <Show when={remote && transferState()}>
        {(t) => (
          <TransferToast
            name={t().name}
            done={t().done}
            total={t().total}
            startedAt={t().startedAt}
            now={transferNow()}
            status={t().status}
            message={t().message}
            onCancel={() => refs.transferAbort?.abort()}
            onDismiss={() => setTransferState(null)}
          />
        )}
      </Show>
      <Show when={tool()?.space===meta()?.id && tool()?.kind==="graph" && meta()?.root} keyed>
        {(folder)=><Dialog title="Import graph" onDismiss={()=>setTool(undefined)}>
          <div class="h-[65vh] overflow-auto"><Loading><ImportGraphPanel root={folder} onOpen={(path)=>{setTool(undefined);openFile(path,true)}}/></Loading></div>
        </Dialog>}
      </Show>
      <Show when={tool()?.space===meta()?.id && tool()?.kind==="resume" && meta()?.id} keyed>
        {(spaceId)=><Loading><ResumePalette spaceId={spaceId} tabs={space()?.tabs??[]} entities={entities?.value}
          remoteTabs={scopedTabs?.snapshot()?.tabs}
          showHistory={(native ? prefs : remotePrefs)?.value?.terminalResumeAgents}
          onDismiss={()=>setTool(undefined)}
          onOpenActive={(id,leaf)=>{if(remote)remoteTabs?.focusTab(id);else if(leaf!=null) activateAgent(id,leaf);else act({kind:"focusTab",tabId:id})}}
        /></Loading>}
      </Show>
      <Show when={workspaceAvailable ? palette() : null}>
        {(mode) => (
          <Loading>
            <WorkspacePalette
              initialMode={mode()}
              handlers={handlers()}
              shortcut={shortcut}
              openShortcuts={() => settings("shortcuts")}
              resumeSessions={()=>setTool({space:meta()?.id??"",kind:"resume"})}
              importGraph={meta()?.root && environment()?.kind==="local"?()=>setTool({space:meta()!.id,kind:"graph"}):undefined}
              openGit={() => void openGitHistory().catch(reportError)}
              connectSsh={openSshPicker}
              openFolder={openFolder}
              openFolderAsSpace={openFolderAsSpace}
              newSpace={() => {
                const env = environment();
                if (!env) return;
                const root = cwd() ?? home() ?? meta()?.root ?? null;
                if (remote) {
                  void commands
                    .workspaceCommand({
                      kind: "createSpace",
                      name: `Space ${(workspace()?.spaces.length ?? 0) + 1}`,
                      root,
                      env,
                    })
                    .catch(reportError);
                  return;
                }
                act({
                  kind: "createSpace",
                  name: `Space ${(workspace()?.spaces.length ?? 0) + 1}`,
                  root,
                  env,
                });
              }}
              switchSpace={switchSpace}
              switchTab={(tabId) =>
                remote && remoteTabs
                  ? remoteTabs.focusTab(tabId)
                  : act({ kind: "focusTab", tabId })
              }
              spaces={workspace()?.spaces ?? []}
              activeSpaceId={meta()?.id}
              tabs={space()?.tabs ?? []}
              activeTab={active()}
              searchable={!!paneRuntime.search()}
              joinable={hasCards()}
              root={explorerRoot()}
              env={environment() ?? { kind: "local" }}
              showHidden={!!prefs?.value?.showHidden}
              onOpenFile={(path, line, column, side) =>
                void openPaletteFile(path, line, column, side).catch(reportError)
              }
              saveAs={
                paneRuntime.editor()?.saveAs
                  ? () =>
                      void runPaneAction(() => paneRuntime.editor()?.saveAs?.())
                  : undefined
              }
              launchAgents={() => launchAgents()}
              checkAgents={() => {
                setWelcomeClosedAt(null);
                setWelcomeSeen(false);
              }}
              insertCommand={paneRuntime.terminal()?.insertCommand}
              onDismiss={() => setPalette(null)}
            />
          </Loading>
        )}
      </Show>
      <Show when={dialog()?.kind === "editor" && meta()}>
        {(s) => (
          <Loading>
            <NewFileDialog
              root={explorerRoot()}
              spaceId={s().id}
              env={s().env}
              dismiss={() => setDialog(null)}
            />
          </Loading>
        )}
      </Show>
      <Show when={agentLaunchDialog()} keyed>
        {(launch) => {
          const closeLauncher = () => setDialog(null);
          const content = () => (
            <Show when={meta()}>
              {(s) => (
                <Loading
                  fallback={
                    <LoadingStatus label="Loading agents…" shape="list" />
                  }
                >
                  <AgentLauncher
                    titled={!!launch.anchor}
                    spaceId={s().id}
                    cwd={root()}
                    env={environment()}
                    commands={
                      (prefs ?? remotePrefs)?.value?.agentLaunchCommands
                    }
                    onRemoteLaunch={
                      remote
                        ? (title, request) => {
                            closeLauncher();
                            app.uncover();
                            // Hooks first, so the agent finds them on start.
                            const hooks = request.hooks
                              ? commands
                                  .agentEnableHooks(request.agent)
                                  .catch(() => undefined)
                              : Promise.resolve();
                            void hooks.then(() =>
                              remoteTabs?.launchAgents(
                                title,
                                request.instances,
                                request.command,
                              ),
                            );
                          }
                        : undefined
                    }
                    onBack={() => {
                      closeLauncher();
                      launch.back?.();
                    }}
                    onLaunched={(tabId, request, ownerId) => {
                      terminalFeature?.launch(tabId, ownerId, request);
                      app.uncover();
                      closeLauncher();
                    }}
                    onManageAgents={() => {
                      closeLauncher();
                      settings("cli-agents");
                    }}
                  />
                </Loading>
              )}
            </Show>
          );
          return launch.anchor ? (
            <Loading>
              <AgentLauncherPopover
                anchor={launch.anchor}
                label="Launch terminal agent"
                offset={6}
                class="w-[340px] max-w-[calc(100vw-16px)] gap-0 overflow-hidden rounded-lg p-1.5"
                onClose={closeLauncher}
              >
                {content()}
              </AgentLauncherPopover>
            </Loading>
          ) : (
            <Dialog title="Launch terminal agent" onDismiss={closeLauncher}>
              {content()}
            </Dialog>
          );
        }}
      </Show>
      {__TYLLER_BENCH__ && BenchBridge && (
        <Loading>
          <BenchBridge
            space={space}
            spaceId={() => meta()?.id}
            renderer={() => prefs?.value?.terminalRenderer ?? "auto"}
          />
        </Loading>
      )}
      <Show when={board()}>
        {(from) => (
          <Loading>
            <TaskBoard
              spaces={boardSpaces()}
              off={(workspace()?.spaces ?? [])
                .filter((s) => !s.orchestration?.enabled)
                .map((s) => s.name)}
              paired={!native}
              view={boardView}
              showWindow={showSpaceWindow}
              spaceId={from().spaceId}
              currentKey={agentsContext()?.key}
              send={workersRequest}
              switchSpace={switchSpace}
              openTask={openChatTask}
              close={() => setBoard(undefined)}
            />
          </Loading>
        )}
      </Show>
      <Show when={welcome()}>
        <Loading>
          <Welcome
            onClose={() => {
              setWelcomeClosedAt(welcomeHost()?.revision ?? 0);
              setWelcomeSeen(true);
            }}
          />
        </Loading>
      </Show>
    </>
  );
  return AppOverlays;
}
