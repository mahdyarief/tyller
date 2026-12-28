import { isCoordinator } from "@/features/orchestration/coordinatorTab";
import type { AppFiles } from "@/app/appFiles";
import { reportError } from "@/app/close";
import {
  AfterFirstShow,
  FileExplorer,
  GitDiffPane,
  GitHistoryPane,
  ReviewPane,
  SourceControlPanel,
} from "@/app/RepositoryViews";
import type { PaneContentData, PaneContentRegistry } from "@/features/panes";
import { createMemo, Loading, lazy, Show } from "solid-js";

const RemoteTerminalView = lazy(() => import("@/web/terminal/RemoteTerminal"), {
  export: "RemoteTerminalView",
});

const RemoteGate = lazy(() => import("@/features/ssh/RemoteGate"), {
  export: "RemoteGate",
});

/** What each kind of tab and sidebar view renders. */
export function createAppViews(app: AppFiles) {
  const {
    environment,
    prefs,
    space,
    heldSpaces,
    heldSpace,
    active,
    remoteTerminals,
    scopedTabs,
    remoteContext,
    remoteGrant,
    remoteTabs,
    narrow,
    chosenSpace,
    workerEnd,
    openTask,
    requestClose,
    remotePrefs,
    workspaceAvailable,
    explorerKey,
    viewRoot,
    meta,
    remote,
    explorerActiveFile,
    openFile,
    setDrawer,
    openFileToSide,
    openFolder,
    openTerminal,
    pinRepository,
    openGitHistory,
    serveWithLiveServer,
    act,
    closeDeleted,
    repository,
    canReplace,
    transferBridge,
    sshHost,
    explorerRoot,
    open,
    openReview,
    previews,
    editorViews,
    terminalFeature,
    props,
    refs,
    later,
  } = app;
  function DiffView(p: PaneContentData<"git-diff" | "git-commit-file">) {
    return (
      <Show when={p.visible}>
        <Loading>
          <GitDiffPane
            tab={p.tab}
            env={environment() ?? null}
            editorFontSize={prefs?.value?.editorFontSize}
            editorTheme={prefs?.value?.editorTheme ?? "auto"}
          />
        </Loading>
      </Show>
    );
  }
  // The most recently used terminals of the shown Space are drawn ahead first.
  const warmOrder = createMemo(() => {
    const view = space();
    return view
      ? [...new Set([...view.tabMru, ...view.tabs.map((tab) => tab.id)])]
      : [];
  });
  // Then the first terminal of each held Space, before a fourth tab here.
  const warmRank = (tabId: number) => {
    const at = warmOrder().indexOf(tabId);
    if (at >= 0) return at < 3 ? at : at + heldSpaces().length;
    const other = heldSpaces().findIndex(
      (id) => heldSpace(id)?.activeTabId === tabId,
    );
    return other < 0 ? undefined : other + 2;
  };
  const RemoteTerminalSurface = (pane: PaneContentData<"terminal">) => (
    <RemoteTerminalView
      tabId={pane.tab.id}
      leafId={pane.leaf.id}
      focused={pane.focused && (pane.tab.id === active()?.id ||
        (isCoordinator(active()) && app.freebuffTab() === pane.tab.id))}
      visible={pane.visible}
      spaceId={() =>
        remoteTerminals().find((t) => t.tab.id === pane.tab.id)?.spaceId ?? null
      }
      scopedTabs={scopedTabs}
      context={remoteContext}
      grant={remoteGrant}
      env={environment}
      allowInput={remoteTabs?.allowInput}
      typingBar={remoteGrant.input && narrow()}
      warmRank={warmRank(pane.tab.id)}
      // A phone's canvas takes about 20 MB at three device pixels per pixel.
      warmLimit={narrow() ? 2 : undefined}
      warmNow={
        pane.leaf.id === pane.tab.activeLeafId &&
        heldSpace(chosenSpace() ?? "")?.activeTabId === pane.tab.id
      }
      onPending={(tabId) => {
        if (pane.focused && app.freebuffTab() !== tabId) remoteTabs?.focusTab(tabId);
      }}
      workerEnd={workerEnd(pane.leaf.id)}
      onOpenTask={openTask}
      onClose={
        remoteGrant.tabs
          ? () => void requestClose({ kind: "tab", tabId: pane.tab.id })
          : undefined
      }
      cursorStyle={remotePrefs?.value?.terminalCursorStyle}
      cursorBlink={remotePrefs?.value?.terminalCursorBlink}
      smartCopyPaste={remotePrefs?.value?.smartCopyPaste}
    />
  );
  const views: PaneContentRegistry = {
    explorer: (p) => (
      <AfterFirstShow visible={p.visible && workspaceAvailable}>
        <Loading>
          <Show
            when={explorerKey()}
            keyed
            fallback={
              <div class="flex h-full flex-col items-center justify-center gap-2 p-6 text-center">
                <div class="text-xs text-muted-foreground">
                  No folder for this space
                </div>
              </div>
            }
          >
            {(_key) => {
              const tree = () => (
                <FileExplorer
                  visible={p.visible}
                  rootPath={viewRoot()}
                  spaceRoot={meta()?.root}
                  spaceId={meta()?.id ?? null}
                  workspace={environment()}
                  preferences={
                    remote
                      ? {
                          showHidden: remotePrefs?.value?.showHidden ?? false,
                          gitDecorations:
                            remotePrefs?.value?.explorerGitDecorations ?? true,
                        }
                      : {
                          showHidden: prefs?.value?.showHidden ?? false,
                          gitDecorations:
                            prefs?.value?.explorerGitDecorations ?? true,
                        }
                  }
                  activeFilePath={explorerActiveFile()}
                  onOpenFile={(path) => {
                    openFile(path);
                    setDrawer(false);
                  }}
                  onOpenFileToSide={(path) => {
                    void openFileToSide(path).catch(reportError);
                    setDrawer(false);
                  }}
                  onPickFolder={
                    !remote
                      ? openFolder
                      : () => {
                          setDrawer(false);
                          openFolder();
                        }
                  }
                  onRevealInTerminal={openTerminal}
                  onOpenInSourceControl={
                    (path) => void pinRepository(path).catch(reportError)
                  }
                  onOpenGitHistory={(path) =>
                    void openGitHistory(path).catch(reportError)
                  }
                  onServeLive={serveWithLiveServer}
                  onPathRenamed={(from, to, env) =>
                    act({
                      kind: "retargetPath",
                      from,
                      to,
                      env: env ?? { kind: "local" },
                    })
                  }
                  onPathsDeleted={closeDeleted}
                  onRepository={() => {
                    // Looked for once per folder, so maybe before `git init`.
                    if (repository.topics() === null) repository.retry();
                  }}
                  canReplacePath={canReplace}
                  pathDropTarget={p.pathDrop}
                  transfer={transferBridge}
                  register={(handle) => {
                    refs.explorer = handle;
                    if (handle && refs.pendingFocus) {
                      refs.pendingFocus = false;
                      handle.focus();
                    }
                    if (handle && refs.pendingSearch) {
                      refs.pendingSearch = false;
                      handle.focusSearch();
                    }
                  }}
                  onError={reportError}
                />
              );
              return (
                <Show when={sshHost()} keyed fallback={tree()}>
                  {(host) => (
                    <RemoteGate
                      host={host}
                      root={(remote ? meta()?.root : explorerRoot()) ?? null}
                    >
                      {tree()}
                    </RemoteGate>
                  )}
                </Show>
              );
            }}
          </Show>
        </Loading>
      </AfterFirstShow>
    ),
    "source-control": (p) => (
      <AfterFirstShow visible={p.visible}>
        <Loading>
          <SourceControlPanel
            visible={p.visible}
            topics={repository.topics()}
            workspace={environment() ?? null}
            openError={repository.error()}
            onRetry={repository.retry}
            fixed={repository.fixed()}
            onPinRepository={(path) =>
              void pinRepository(path).catch(reportError)
            }
            onFollowRepositoryContext={() =>
              void pinRepository(null).catch(reportError)
            }
            onNavigateToPath={openTerminal}
            onOpenFile={openFile}
            onOpenDiff={open}
            onOpenHistory={() => openGitHistory().catch(reportError)}
            onOpenReview={
              later.localSpace() ? () => openReview().catch(reportError) : undefined
            }
          />
        </Loading>
      </AfterFirstShow>
    ),
    review: (p) => (
      <AfterFirstShow visible={p.visible}>
        <Loading>
          <ReviewPane
            repoRoot={p.tab.repoRoot}
            workspace={environment() ?? null}
            visible={p.visible}
            revision={repository.summary()}
            agents={later.detectedAgents()}
            insert={(agent, text, may) =>
              later.insert(agent.tabId, text, agent.pane, may)
            }
          />
        </Loading>
      </AfterFirstShow>
    ),
    "git-history": (p) => (
      <Show when={p.visible}>
        <Loading>
          <GitHistoryPane
            repoRoot={p.tab.repoRoot}
            workspace={environment() ?? null}
            active={p.visible}
            onOpenFile={open}
            registerCapabilities={p.registerCapabilities}
            onFocusSearch={() => refs.focusSearch?.()}
          />
        </Loading>
      </Show>
    ),
  };
  const registry: PaneContentRegistry = {
    ...views,
    ...previews.registry,
    ...editorViews,
    "git-diff": DiffView,
    "git-commit-file": DiffView,
    get terminal() {
      if (remote) return RemoteTerminalSurface;
      return prefs?.value && environment()
        ? terminalFeature?.Terminal
        : undefined;
    },
    ...props.registry,
  };
  return {
    registry,
  };
}

export type AppViews = AppFiles & ReturnType<typeof createAppViews>;
