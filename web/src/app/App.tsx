import { listShells, remoteShellLoader } from "@/features/terminal/lib/shells";
import { CloseDialog, Prompt } from "@/app/CloseDialog";
import { setWelcomeSeen, welcomeOpen } from "@/app/welcomeSeen";
import type { ClosePlan } from "@/core/commands";
import { reportError } from "@/app/close";
import { workspacePathOpen } from "@/web/remoteApi";
import { toast } from "@/ui/toast";
import { repositorySummary } from "@/app/repositorySummary";
import {
  AfterFirstShow,
  FileExplorer,
  GitDiffPane,
  GitHistoryPane,
  ReviewPane,
  SourceControlPanel,
} from "@/app/repositoryViews";
import { createTabSwitcher } from "@/app/TabSwitcher";
import { installThemeEditing } from "@/app/theme-editing/themeEditBridge";
import { createWindowLifecycle } from "@/app/windowLifecycle";
import {
  type AgentEntity_Serialize,
  type AgentsSummary_Serialize,
  type CloseTarget,
  commands,
  type OpenTab_Deserialize,
  type PaneAction_Deserialize,
  renderedWorkspaceStamp,
  type ShellInfo,
  type Settings_Serialize,
  type Tab_Serialize,
  type WorkspaceCommand_Deserialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { IS_WINDOWS, KEY_SEP } from "@/core/platform";
import { pathBasename } from "@/core/pathParent";
import { getRemoteContext, hasFullAccess, isRemoteWorkspace } from "@/core/remoteWorkspace";
import { useStateStreamToken, useTopic } from "@/core/state";
import { errorMessage } from "@/core/errorMessage";
import { workspaceTopics } from "@/core/workspace";
import { keyedTopic } from "@/core/keyedTopic";
import { createAgentDecisionReadiness, displayAgent } from "@/features/agents";
import { sessionStatus } from "@/features/agents/monitor/activity";
import { reportBrowserBellFocus } from "@/features/agents/lib/notify";
import { loadBenchBridge } from "@/features/bench";
import { installControlBridge } from "@/features/control";
import { editorRegistry } from "@/features/editor";
import type { FileExplorerHandle } from "@/features/explorer";
import { explorerViewRoot } from "@/features/explorer/lib/cwdFollow";
import { folderSpaceName } from "@/features/spaces/lib/folderSpaceName";
import { keepExplorerSpaces } from "@/features/explorer/lib/places";
import { Header } from "@/features/header";
import {
  activeTerminalCwd,
  WorkspaceInputBar,
} from "@/features/input-bar";
import { LspProvider, loadLspStatusPill } from "@/features/lsp";
import { loadWorkspacePalette } from "@/features/palette";
import {
  capturePaneBounds,
  createEditorOpener,
  createPaneRuntime,
  PaneContent,
  type PaneContentData,
  type PaneContentRegistry,
  PaneTree,
  type CardDrop,
  type CardNode,
  cardStyle,
  createCardLayout,
  dropEdge,
  type Edge,
  FULL,
  mainTabCards,
  MAX_CARDS,
  WorkspaceCards,
} from "@/features/panes";
import { previewRegistry } from "@/features/preview";
import { isAllowedPreviewUrl } from "@/features/preview/lib/previewUrl";
import { setPreviewNavigator } from "@/features/preview/lib/navigator";
import {
  installShortcuts,
  type ShortcutHandlers,
  SHELL_KEYS,
  shellShortcutDisabled,
  shortcutLabel,
  tabDigit,
} from "@/features/shortcuts";
import { createSidebar, Sidebar, type SidebarView } from "@/features/sidebar";
import {
  diagnosticsByPath,
  problemCount,
} from "@/features/editor/lib/diagnosticsStore";
import { SpaceSwitcher } from "@/features/spaces";
import { StatusBar } from "@/features/statusbar";
import {
  folderName,
  sshHosts, sshReadyEpochs,
  openSshPicker,
  setSshFolderHandler,
} from "@/features/ssh/connections";
import { dyPrefs } from "@/core/dyPrefs";
import { useNarrowViewport } from "@/core/useNarrowViewport";
import { isRemoteRuntime } from "@/lib/remoteRuntime";
import {
  remoteScmSummarySignal,
  useRemoteScm,
} from "@/features/web-remote/remoteScm";
import type {
  RemoteAccessBridge,
  RemoteAccessInfo,
} from "@/features/web-remote/RemoteAccessPill";
const TransferToast = lazy(() => import("@/features/web-remote/transfers/TransferToast"), {
  export: "TransferToast",
});
import { groupStrip, loadAgentLauncher, TabBar } from "@/features/tabs";


import type { createTerminalFeature } from "@/features/terminal";
import {
  loadTerminalDiagnostics,
  terminalDiagnosticsEnabled,
} from "@/features/terminal";
const HostBridge = lazy(() => import("@/features/terminal/lib/HostBridge"), {
  export: "HostBridge",
});
const UpdaterNotice = lazy(() =>
  import("@/features/updater").then((m) => ({ default: m.UpdaterNotice })),
);
import { Dialog } from "@/ui/dialog";
import type {
  UsagePanelProps,
  UsageSnapshot,
} from "@/features/agents/usage/UsagePanel";
import AgentsButton from "@/features/orchestration/AgentsButton";
import WaitingSpaces from "@/features/orchestration/WaitingSpaces";
import "@/features/orchestration/panelControls.css";
import type { WorkerEnd } from "@/features/terminal/EndedTerminal";
import { newRequestId } from "@/features/orchestration/approveGroup";
import type { RulesPlace } from "@/features/orchestration/rules";
import type {
  DetectedAgent,
  WorkerRequest,
  WorkerResult,
} from "@/features/orchestration/WorkerPanel";
import { workerStatus } from "@/features/orchestration/workerStatus";
import { isTauri, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { homeDir } from "@tauri-apps/api/path";
import {
  type Accessor,
  createEffect,
  createMemo,
  createRoot,
  createSignal,
  For,
  Loading,
  lazy,
  onCleanup,
  Show,
} from "solid-js";
import { Portal } from "@solidjs/web";

const LspStatusPill = lazy(loadLspStatusPill, {
  export: "LspStatusPill",
});

// Remote terminal pulls in the adapted ghostty model; keep it out of the
// native startup graph.
const TabSwitcherHud = lazy(() => import("@/app/TabSwitcherHud"));
const Welcome = lazy(() => import("@/app/Welcome"), { export: "Welcome" });
const DiagramPanel = lazy(() => import("@/features/diagram/DiagramPanel"));
const WorkerPanel = lazy(() => import("@/features/orchestration/WorkerPanel"));
const ApprovalBar = lazy(() => import("@/features/orchestration/ApprovalBar"));
const UsagePanel = lazy(() => import("@/features/agents/usage/UsagePanel"));
const WorkspaceAgents = lazy(() => import("@/features/sidebar/WorkspaceAgents"));
const RemoteTerminalView = lazy(() => import("@/web/terminal/RemoteTerminal"), {
  export: "RemoteTerminalView",
});

const RemoteSettings = lazy(() => import("@/features/settings"), {
  export: "SettingsWindow",
});
// The four remote-only panels share one chunk (`panels.ts`) so their dialog
// chrome is compressed once; each entry still lazy-loads only when used.
const RemoteStatusControls = lazy(
  () => import("@/features/web-remote/panels"),
  { export: "RemoteStatusControls" },
);
const RemoteAccessPill = lazy(() => import("@/features/web-remote/panels"), {
  export: "RemoteAccessPill",
});
const RemoteDrawer = lazy(() => import("@/features/web-remote/panels"), {
  export: "RemoteDrawer",
});
const SshStatusItems = lazy(() => import("@/features/ssh/SshStatusItems"), {
  export: "SshStatusItems",
});
const DesktopTabsPanel = lazy(() => import("@/features/web-remote/panels"), {
  export: "DesktopTabsPanel",
});
const ProblemsPanel = lazy(() => import("@/features/web-remote/panels"), {
  export: "ProblemsPanel",
});
const BrowserFolderPicker = lazy(() => import("@/features/web-remote/panels"), {
  export: "BrowserFolderPicker",
});

const NewFileDialog = lazy(() => import("@/app/NewFileDialog"), {
  export: "NewFileDialog",
});
const RemoteGate = lazy(() => import("@/features/ssh/RemoteGate"), {
  export: "RemoteGate",
});
const SshDialogs = lazy(() => import("@/features/ssh/SshDialogs"), {
  export: "SshDialogs",
});

const AgentLauncher = lazy(loadAgentLauncher, { export: "AgentLauncher" });
const AgentLauncherPopover = lazy(() => import("@/ui/AnchoredPopover"));
const ResumePalette = lazy(()=>import("@/features/palette/ResumePalette"));
const ImportGraphPanel = lazy(()=>import("@/features/import-graph/ImportGraphPanel"));
const WorkspacePalette = lazy(loadWorkspacePalette);
const BenchBridge = __TYLLER_BENCH__ ? lazy(loadBenchBridge) : null;

function filePath(tab?: Tab_Serialize) {
  if (tab?.kind === "editor" || tab?.kind === "markdown") return tab.path;
  if (tab?.kind !== "git-diff" && tab?.kind !== "git-commit-file") return null;
  return /^([A-Za-z]:|\/|\\)/.test(tab.path)
    ? tab.path
    : `${tab.repoRoot.replace(/[\\/]+$/, "")}/${tab.path}`;
}

async function runPaneAction(action: () => void | Promise<void>) {
  try {
    await action();
  } catch (error) {
    reportError(error);
  }
}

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

export function App(props: {
  registry?: PaneContentRegistry;
  terminals?: typeof createTerminalFeature;
  tabs?: typeof import("@/web/tabs");
  spaceWindowId?: string | null;
}) {
  const remote = isRemoteWorkspace();
  const remoteContext = remote ? getRemoteContext() : null;
  const native = isTauri() && !remote;
  const windowLabel = props.spaceWindowId
    ? `space-${props.spaceWindowId}`
    : remote
      ? (getRemoteContext()?.session.label ?? "remote-0")
      : "main";
  const narrow = useNarrowViewport();
  // /app/ on a phone swaps the resizable sidebar for a drawer (§8.2).
  const drawerMode = () => remote && narrow();
  const [drawer, setDrawer] = createSignal(false);
  const remoteAccessBridge: RemoteAccessBridge = {
    invoke: (cmd, args) => invoke(cmd, args),
    listen: async (onInfo) =>
      listen<RemoteAccessInfo>("tyller:remote-access", (event) =>
        onInfo(event.payload),
      ),
    openSettings: () => settings("remote"),
  };
  const workspaceAvailable = native || remote;
  // Set further down, where the page knows its Spaces and what it shows.
  const [heldSpaces, setHeldSpaces] = createSignal<readonly string[]>([]);
  const { workspace, space, heldSpace } = workspaceTopics(
    workspaceAvailable,
    props.spaceWindowId,
    heldSpaces,
  );
  installThemeEditing({ native, workspace, space, reportError });
  const scopedTabs =
    remote && remoteContext && props.tabs
      ? props.tabs.createTabsSnapshot({
          session: remoteContext.session.id,
          documentNonce: remoteContext.documentNonce,
        })
      : undefined;
  const remoteGrant = remoteContext?.grant ?? {
    input: false,
    tabs: false,
    app: false,
  };
  let transferAbort: AbortController | null = null;
  const [transferState, setTransferState] = createSignal<{
    name: string;
    done: number;
    total: number;
    startedAt: number;
    status: "uploading" | "copying" | "done" | "error" | "cancelled";
    message?: string;
  } | null>(null);
  const [transferNow, setTransferNow] = createSignal(Date.now());
  createEffect(
    () => transferState(),
    (t) => {
      if (!t || (t.status !== "uploading" && t.status !== "copying")) return;
      const id = setInterval(() => setTransferNow(Date.now()), 500);
      onCleanup(() => clearInterval(id));
    },
  );
  const transferBridge = remote
    ? {
        async upload(files: File[], destDir: string) {
          if (transferAbort) throw new Error("A transfer is already running");
          const controller = new AbortController();
          transferAbort = controller;
          const { planFromFiles } = await import(
            "@/features/web-remote/transfers/uploadPlan"
          );
          const plan = planFromFiles(files);
          const firstName = plan.files[0]?.path.split("/").pop();
          const name =
            plan.files.length === 1
              ? firstName || plan.files[0].path
              : plan.files.length > 1
                ? `${plan.files.length} files`
                : plan.dirs[0]?.split("/").pop() || "folder";
          const total = plan.files.reduce((sum, file) => sum + file.size, 0);
          const startedAt = Date.now();
          setTransferNow(startedAt);
          setTransferState({ name, done: 0, total, startedAt, status: "uploading" });
          try {
            const { runUpload } = await import(
              "@/features/web-remote/transfers/upload"
            );
            await runUpload(plan, destDir, {
              workspace: environment(),
              signal: controller.signal,
              onProgress: ({ done, total: t }) =>
                setTransferState((current) =>
                  current ? { ...current, done, total: t } : current,
                ),
            });
            setTransferState((current) =>
              current
                ? { ...current, done: total, status: "done", message: `In ${destDir}` }
                : current,
            );
            return { failed: [] as string[] };
          } catch (error) {
            const aborted =
              (error as { name?: string })?.name === "AbortError" ||
              controller.signal.aborted;
            setTransferState((current) =>
              current
                ? {
                    ...current,
                    status: aborted ? "cancelled" : "error",
                    message: aborted
                      ? "Nothing was written to the folder."
                      : String((error as Error)?.message ?? error),
                  }
                : current,
            );
            throw error;
          } finally {
            if (transferAbort === controller) transferAbort = null;
          }
        },
        async downloadFile(path: string) {
          const { downloadPaths } = await import(
            "@/features/web-remote/transfers/download"
          );
          await downloadPaths([path], environment());
        },
        async downloadZip(paths: string[]) {
          const { downloadPaths } = await import(
            "@/features/web-remote/transfers/download"
          );
          await downloadPaths(paths, environment());
        },
        cancel() {
          transferAbort?.abort();
          transferAbort = null;
        },
      }
    : null;
  function serveWithLiveServer(path: string) {
    void (async () => {
      const { liveServerUrl, useLiveServerStore } = await import(
        "@/features/live-server/liveServer"
      );
      try {
        const server = await useLiveServerStore
          .getState()
          .start(path, { workspace: environment() });
        open({ kind: "preview", url: liveServerUrl(server, path) });
      } catch (e) {
        reportError(e);
      }
    })();
  }
  const prefs = native
    ? (useTopic("settings") as { value?: Settings_Serialize })
    : undefined;
  // /app/ reads the agent start commands for its launcher and a few terminal
  // and explorer choices; no other desktop setting applies to the page.
  const remotePrefs = remote
    ? (useTopic("settings") as { value?: Settings_Serialize })
    : undefined;
  if (native && terminalDiagnosticsEnabled()) {
    void loadTerminalDiagnostics()
      .then(({ installTerminalDiagnostics }) =>
        installTerminalDiagnostics(
          () => prefs?.value?.terminalRenderer ?? "auto",
        ),
      )
      .catch(reportError);
  }
  const decisions = remote
    ? (useTopic("cli-decisions") as { value?: import("@/features/header/Header").WebDecision[] })
    : undefined;
  const entities = native
    ? (useTopic("agents") as { value?: Record<string, AgentEntity_Serialize> })
    : undefined;
  const summary = native || remote
    ? (useTopic("agents:summary") as { value?: AgentsSummary_Serialize })
    : undefined;
  const meta = createMemo(() =>
    workspace()?.spaces.find((s) => s.id === workspace()?.activeId),
  );
  const [panelKind, setPanelKind] = createSignal<"agents" | "usage">();
  let panelReturnFocus: HTMLElement | null = null;
  function openPanel(kind: "agents" | "usage") {
    if (panelKind() === undefined) {
      const current = document.activeElement;
      panelReturnFocus =
        current instanceof HTMLElement && current !== document.body
          ? current
          : null;
    }
    setPanelKind(kind);
  }
  function closePanel() {
    if (panelKind() === undefined) return;
    setPanelKind(undefined);
    const target = panelReturnFocus;
    panelReturnFocus = null;
    if (target?.isConnected) queueMicrotask(() => target.focus());
  }
  function toggleAgentsPanel() {
    if (panelKind() === "agents") closePanel();
    else openPanel("agents");
  }
  function toggleUsagePanel() {
    if (panelKind() === "usage") closePanel();
    else openPanel("usage");
  }
  const spacePanelKey = createMemo(
    () => `${remoteContext?.session.label ?? "local"}:${meta()?.id ?? ""}`,
  );
  createEffect(spacePanelKey, () => {
    setPanelKind(undefined);
    panelReturnFocus = null;
  });
  const spaceContext = (current: ReturnType<typeof meta>) => {
    const bootId = workspace()?.stamp?.bootId;
    if (!bootId || !current) return;
    const control = current.orchestration;
    const activationEpoch = control?.activationEpoch ?? 0;
    return {
      name: current.name,
      spaceId: current.id,
      bootId,
      enabled: control?.enabled === true,
      revision: control?.revision ?? 0,
      activationEpoch,
      key: JSON.stringify([bootId, current.id, activationEpoch]),
    };
  };
  // Equal for the same Space sent again: a new value would rebuild the panel,
  // whose subscription makes the host send everything once more, without end.
  const panelContext = createMemo(() => spaceContext(meta()), {
    equals: (a, b) => JSON.stringify(a) === JSON.stringify(b),
  });
  const canManageWorkers = () =>
    native ||
    (meta() as { orchestrationManage?: boolean } | undefined)
      ?.orchestrationManage === true;
  const [workerRights, setWorkerRights] = createSignal<
    Record<string, boolean>
  >({});
  type WorkerCall = {
    spaceId: string;
    bootId: string;
    activationEpoch: number;
    kind: string;
    [key: string]: unknown;
  };
  function workersRequest<T = WorkerResult>(request: WorkerCall): Promise<T> {
    const { spaceId, bootId, activationEpoch, ...action } = request;
    return invoke<T>("orchestration_workers", {
      request: { spaceId, bootId, activationEpoch, action },
    }).then((result) => {
      if (
        action.kind === "list" &&
        result &&
        typeof (result as WorkerResult).canStart === "boolean"
      ) {
        const can = (result as WorkerResult).canStart === true;
        setWorkerRights((previous) =>
          previous[spaceId] === can
            ? previous
            : { ...previous, [spaceId]: can },
        );
      }
      return result;
    });
  }
  async function panelSend(request: WorkerRequest): Promise<WorkerResult> {
    const context = panelContext();
    if (
      request.kind === "list" &&
      context?.spaceId === request.spaceId &&
      !context.enabled
    ) {
      // The host names the options it adds; without the right to view it refuses.
      const manage = canManageWorkers();
      return workersRequest<WorkerResult>(request).catch(() => ({
        runs: [],
        canStart: manage,
        canManage: manage,
      }));
    }
    return workersRequest<WorkerResult>(request);
  }
  const workersTopic = keyedTopic(
    () => {
      const context = panelContext();
      return context?.enabled ? context.spaceId : undefined;
    },
    (spaceId) =>
      useTopic(`workers:${spaceId}`) as {
        value?: {
          activationEpoch: number;
          revision: number;
          waiting?: number;
        };
      },
  );
  const [workerEnds, setWorkerEnds] = createSignal<WorkerEnd[]>([]);
  const workerEnd = (leafId: number) =>
    workerEnds().find((end) => end.pane === leafId);
  const [openRun, setOpenRun] = createSignal<{ runId: string }>();
  const openTask = (runId: string) => {
    setOpenRun({ runId });
    openPanel("agents");
  };
  const [sidebarWorkers, setSidebarWorkers] = createSignal<{
    spaceId: string;
    key: string;
    coordinator?: {
      tabId?: number;
      name?: string;
      state?: string;
      provider?: string;
    };
    children: {
      tabId?: number;
      tabName: string;
      title?: string;
      provider?: string;
      status: string;
      updatedAt?: number;
    }[];
  }>();
  let sidebarWorkersQuery = "";
  let sidebarWorkersSeq = 0;
  createEffect(
    () => {
      const context = panelContext();
      const topic = workersTopic();
      if (!context?.enabled) return null;
      const revision =
        topic?.value?.activationEpoch === context.activationEpoch
          ? topic.value.revision
          : undefined;
      return { context, queryKey: `${context.key}:${revision ?? "none"}` };
    },
    (value) => {
      if (!value) {
        setSidebarWorkers(undefined);
        setWorkerEnds([]);
        sidebarWorkersQuery = "";
        return;
      }
      if (value.queryKey === sidebarWorkersQuery) return;
      sidebarWorkersQuery = value.queryKey;
      const context = value.context;
      const current = ++sidebarWorkersSeq;
      void workersRequest<WorkerResult>({
        spaceId: context.spaceId,
        bootId: context.bootId,
        activationEpoch: context.activationEpoch,
        kind: "list",
      })
        .then((result) => {
          if (current !== sidebarWorkersSeq) return;
          const state = result.coordinatorState;
          setWorkerEnds(result.ended ?? []);
          setSidebarWorkers({
            spaceId: context.spaceId,
            key: context.key,
            coordinator: state
              ? {
                  tabId: state.tabId,
                  name: state.name,
                  state: state.state,
                  provider: state.provider,
                }
              : undefined,
            children: (result.runs ?? [])
              .filter((run) => run.child)
              .map((run) => ({
                tabId: run.tabId,
                tabName: run.tabName,
                title: run.title,
                provider: run.provider,
                status: workerStatus(run, result.tasks),
                updatedAt: run.updatedAt,
              })),
          });
        })
        .catch(() => {
          if (current !== sidebarWorkersSeq) return;
          setSidebarWorkers((previous) =>
            previous?.spaceId === context.spaceId ? undefined : previous,
          );
        });
    },
  );
  const environmentKey = createMemo(() => {
    const env = meta()?.env;
    if (env?.kind === "wsl") return `wsl:${env.distro}`;
    if (env?.kind === "ssh") return `ssh:${env.host}`;
    return env?.kind;
  });
  const environment = createMemo<WorkspaceEnv | undefined>(() => {
    const key = environmentKey();
    return key === "local"
      ? { kind: "local" }
      : key === undefined
        ? undefined
        : key.startsWith("wsl:")
          ? { kind: "wsl", distro: key.slice(4) }
          : { kind: "ssh", host: key.slice(4) };
  });
  const sshHost = () => {
    const env = environment();
    return env?.kind === "ssh" ? env.host : null;
  };
  const active = createMemo(() =>
    space()?.tabs.find((tab) => tab.id === space()?.activeTabId),
  );
  /** A change of the cards; on a page it waits for the ones before it. */
  const cardCommand = (command: WorkspaceCommand_Deserialize): Promise<boolean> =>
    remote
      ? (remoteTabs?.run(command) ?? Promise.resolve(false))
      : commands.workspaceCommand(command).then(
          () => true,
          (error) => {
            reportError(error);
            return false;
          },
        );
  /** The tab in front of the first card that is not in use. */
  const secondaryTabId = () => {
    const current = cards.cardOf(space()?.activeTabId ?? undefined);
    return (
      cards.layout()?.cards.find((card) => card !== current)?.activeTabId ??
      null
    );
  };
  const splitTab = async (tabId: number, edge: Edge, targetId?: number) => {
    const own = cards.cardOf(tabId);
    const target = targetId ?? own?.tabs.find((id) => id !== tabId);
    return (
      target !== undefined &&
      cardCommand({ kind: "splitCard", tabId, targetTabId: target, edge })
    );
  };
  /** A page may open only folders inside the Space's own. */
  const openable = (folder: string | null) => {
    if (!remote) return folder;
    const top = meta()?.root;
    return top ? explorerViewRoot(folder, top) : null;
  };
  const openMainTab = () =>
    cardCommand({
      kind: "openWorkspace",
      spaceId: meta()?.id ?? "",
      cwd: openable(root()),
    });
  /** Opens a terminal in a card of its own beside the card that shows `tabId`,
   * in the same folder. */
  const openBeside = async (tabId: number, edge: "right" | "down") => {
    if ((cards.layout()?.cards.length ?? 0) >= MAX_CARDS) return;
    const tab = space()?.tabs.find((item) => item.id === tabId);
    // As upstream: a private terminal shares its main tab with no other.
    if (tab?.kind === "terminal" && tab.private) {
      const direction = edge === "right" ? "row" : "col";
      await commands
        .workspacePane(tabId, { kind: "split", direction })
        .catch(reportError);
      return;
    }
    const id = await commands
      .workspaceCommand({
        kind: "openTab",
        spaceId: meta()?.id ?? "",
        activate: false,
        tab: {
          kind: "terminal",
          cwd: openable(activeTerminalCwd(tab) ?? root()),
          blocks: false,
          private: false,
        },
      })
      .catch(reportError);
    if (typeof id !== "number") return;
    await splitTab(id, edge, tabId);
    cards.setMax(undefined);
    focusTab(id);
  };
  /** Splits a tab off its card, or opens a terminal beside a tab that is alone. */
  const splitOrOpen = async (tabId: number, edge: "right" | "down") => {
    if (cards.cardOf(tabId)?.tabs.length === 1) return openBeside(tabId, edge);
    if (await splitTab(tabId, edge)) focusTab(tabId);
  };
  /** The key splits the card; a tab with splits of its own goes on splitting inside. */
  const splitByKey = (edge: "right" | "down") => {
    const tab = active();
    if (!tab) return;
    if (drawerMode() || (tab.kind === "terminal" && tab.tree.kind === "split"))
      pane({ kind: "split", direction: edge === "right" ? "row" : "col" });
    else void openBeside(tab.id, edge);
  };
  const placeTab = (
    tabId: number,
    targetTabId: number,
    edge: "before" | "after" = "after",
  ) => cardCommand({ kind: "placeTab", tabId, targetTabId, edge });
  const joinCard = async (tabId: number, card: CardNode | undefined) => {
    const last = card?.tabs.at(-1);
    if (last !== undefined && (await placeTab(tabId, last))) focusTab(tabId);
  };
  /** The main tab in front has several cards; a phone shows them as one. */
  const hasCards = () => {
    const id = shownTabId() ?? -1;
    return !!shownView()?.tabGroups?.find((group) => group.tabs.includes(id))?.layout;
  };
  /** Undoes a split: every tab of the card goes to the card beside it. */
  const joinWithNeighbour = async (tabId: number) => {
    // On a phone the tab in front stays there, whichever tab the menu was of.
    const activate = !drawerMode();
    const own = cards.cardOf(tabId)?.tabs.slice() ?? [];
    const run = () => cardCommand({ kind: "joinCard", tabId, activate });
    if (!(await cards.join(tabId, run)) || !activate) return;
    // The button had the keyboard and is gone with its card.
    for (let wait = 0; wait < 60; wait++) {
      const card = cards.cardOf(tabId);
      if (shownTabId() === tabId && card?.tabs.some((id) => !own.includes(id))) break;
      await new Promise((done) => setTimeout(done, 25));
    }
    await new Promise((done) => requestAnimationFrame(done));
    if (shownTabId() === tabId) paneRuntime.focusTab(tabId);
  };
  const nextCard = (delta = 1) => {
    const all = cards.layout()?.cards ?? [];
    const at = all.findIndex((card) =>
      card.tabs.includes(space()?.activeTabId ?? -1),
    );
    return all[(at + delta + all.length) % all.length];
  };
  /** Resolves when the tab is in front and its terminal has the keyboard, so
   * that a menu or dialog opened next keeps it. */
  const useCardOf = async (id: number | null) => {
    if (id === null || id === shownTabId()) return;
    focusTab(id);
    for (let wait = 0; wait < 60 && shownTabId() !== id; wait++)
      await new Promise((done) => setTimeout(done, 25));
    await new Promise((done) => requestAnimationFrame(done));
  };
  const resizeCards = (splitId: number, ratios: number[]) =>
    cardCommand({
      kind: "resizeCards",
      spaceId: meta()?.id ?? "",
      splitId,
      ratios,
    });
  const [cardDrop, setCardDrop] = createSignal<CardDrop>();
  /** What a tab dropped at this point of the cards does. */
  const dropAt = ({ x, y }: { x: number; y: number }): CardDrop | undefined => {
    for (const frame of surface.querySelectorAll<HTMLElement>("[data-card]")) {
      const box = frame.getBoundingClientRect();
      if (x < box.left || x > box.right || y < box.top || y > box.bottom)
        continue;
      const bar = frame.firstElementChild?.getBoundingClientRect().height ?? 0;
      return {
        card: Number(frame.dataset.card),
        edge:
          y < box.top + bar
            ? "center"
            : dropEdge(new DOMRect(box.x, box.y + bar, box.width, box.height - bar), x, y),
      };
    }
  };
  /** Nothing happens where the drop would leave the cards as they are. */
  const usefulDrop = (tabId: number, drop: CardDrop | undefined) => {
    const own = cards.cardOf(tabId);
    const same = drop !== undefined && !!own?.tabs.includes(drop.card);
    if (!drop || !own || (same && (drop.edge === "center" || own.tabs.length === 1)))
      return;
    const full = (cards.layout()?.cards.length ?? 0) >= MAX_CARDS;
    if (drawerMode()) return;
    return drop.edge !== "center" && full && own.tabs.length > 1 ? undefined : drop;
  };
  const paneRuntime = createPaneRuntime(active, () => meta()?.id);
  if (workspaceAvailable) {
    const pageRequests = remote ? useTopic("control-requests") : undefined;
    installControlBridge({
      requests: pageRequests && (() => pageRequests.value),
      toolView: () => {
        const secondary = secondaryTabId();
        const top = cards.layout()?.dividers[0]?.split;
        return {
          space: meta()?.id ?? "",
          tabs: space()?.tabs ?? [],
          active: space()?.activeTabId ?? undefined,
          secondary,
          ratio: top?.ratios[0] ?? 0.5,
          split: (id) => {
            const current = space()?.activeTabId;
            if (current == null) return;
            if (id !== null)
              void (cards.many()
                ? undefined
                : splitTab(id, "right", current));
            else
              for (const tab of cards.cardOf(secondary ?? undefined)?.tabs ?? [])
                void placeTab(tab, current);
          },
          resize: (ratio) => {
            if (top?.ratios.length === 2)
              void resizeCards(top.id, [ratio, 1 - ratio]);
          },
          focus: async (tabId) =>
            commands.workspaceCommand({ kind: "focusTab", tabId }),
        };
      },
      secondary: !!props.spaceWindowId,
      ready: () => workspace()?.activeId != null,
      navigate: paneRuntime.navigateEditor,
      // A page has no list of editors in other spaces, only its own tabs.
      editor: (spaceId, path) => remote
        ? meta()?.id===spaceId
          ? space()?.tabs.find((tab) => tab.kind==="editor" && tab.path===path)?.id
          : undefined
        : workspace()?.openEditors?.find(
        (entry) => entry.spaceId===spaceId && entry.tab.kind==="editor" && entry.tab.path===path
      )?.tab.id,
      beside: (spaceId,origin,tabId)=>{
        if (meta()?.id!==spaceId || space()?.activeTabId!==origin ||
            window.innerWidth<900 || origin===null || cards.many()) return false;
        void splitTab(tabId, "right", origin);
        return true;
      },
    });
  }
  const cwd = createMemo(() => activeTerminalCwd(active()));
  const activeTerminal = () => {
    const tab = active();
    return tab?.kind === "terminal" ? tab : undefined;
  };
  const blockTab = () => !!activeTerminal()?.blocks;
  const [resolvedHome, setHome] = createSignal<{
    env: WorkspaceEnv | undefined;
    path: string;
  }>();
  // The new workspace can render before effects for the previous one clean up.
  const home = createMemo(() => {
    const value = resolvedHome();
    return value && (remote || value.env === environment()) ? value.path : null;
  });
  const [zen, setZen] = createSignal(false);
  const streamToken = workspaceAvailable ? useStateStreamToken() : undefined;
  if (remote) {
    createEffect(
      () => streamToken?.(),
      (token) => token ? reportBrowserBellFocus(commands.agentFocus) : undefined,
    );
  }
  createAgentDecisionReadiness(
    () => !!streamToken?.() && !!entities?.value && !!summary?.value && !zen(),
  );
  const [moveRequest, setMoveRequest] = createSignal<string>();
  // This page slept and another tab of the device has its Space now.
  const takenSpace = createMemo(
    () => (workspace() as { taken?: string } | undefined)?.taken,
  );
  createEffect(takenSpace, (id) => {
    setMoveRequest(id);
  });
  const [overview, setOverview] = createSignal(false);
  const [tool,setTool]=createSignal<{space:string;kind:"graph"|"resume"}>();
  const [palette, setPalette] = createSignal<
    "commands" | "files" | "content" | null
  >(null);
  const [welcomeClosedAt, setWelcomeClosedAt] = createSignal<number | null>(null);
  const welcomeHost = () =>
    (native ? prefs : remotePrefs)?.value as
      | (Settings_Serialize & { revision?: number })
      | undefined;
  const welcome = createMemo(
    () =>
      !props.spaceWindowId &&
      welcomeOpen(
        welcomeHost(),
        welcomeClosedAt(),
        (summary?.value?.waitingCount ?? 0) > 0 ||
          (decisions?.value?.length ?? 0) > 0,
      ),
  );
  const [dialog, setDialog] = createSignal<
    | { kind: "editor" }
    | { kind: "agents"; back?: () => void; anchor?: HTMLButtonElement }
    | null
  >(null);
  const agentLaunchDialog = () => {
    const current = dialog();
    return current?.kind === "agents" ? current : null;
  };
  function launchAgents(back?: () => void, anchor?: HTMLButtonElement) {
    setDialog({ kind: "agents", back, anchor });
  }
  const [deletedCloseResolver, setDeletedCloseResolver] =
    createSignal<((value: boolean) => void) | null>(null);
  const [deletedCloseIds, setDeletedCloseIds] = createSignal<number[]>([]);
  const [pendingSpace, setPendingSpace] = createSignal<{
    id: string;
    tabs: number;
  } | null>(null);
  /** Tabs of a page the host asks about before it closes them. */
  const [pendingTabClose, setPendingTabClose] = createSignal<{
    ids: number[];
    target: CloseTarget;
  } | null>(null);
  const [devServers, setDevServers] = createSignal<
    ReadonlyMap<string, readonly string[]>
  >(new Map());
  const onDevServer = (event: {
    spaceId: string;
    paneId: string;
    ptyInstance: string;
    url: string;
  }) => {
    setDevServers((prev) => {
      const urls = prev.get(event.spaceId) ?? [];
      if (urls.includes(event.url)) return prev;
      const next = new Map(prev);
      next.set(event.spaceId, [...urls, event.url]);
      return next;
    });
  };
  // Installed shells for the TabBar Terminal submenu (row 73).
  const [shells, setShells] = createSignal<readonly ShellInfo[]>([]);
  if (workspaceAvailable) {
    const loadRemote=remoteShellLoader((host)=>invoke<string[]>("remote_shells",{host}));
    createEffect(()=> {
      const host=sshHost();
      return {host, ready: !host || sshHosts()[host]?.state==="ready", epoch:host?sshReadyEpochs()[host]??0:0};
    },({host,ready,epoch})=>{
      setShells([]);
      if(!ready)return;
      let live=true;
      const result=host?loadRemote(host,epoch):listShells();
      void result.then(paths=>{if(live)setShells(paths)}).catch(()=>{});
      return ()=>{live=false};
    });
  }
  /** Panes on screen, by tab. */
  const visible = new Map<number, readonly number[]>();
  let explorer: FileExplorerHandle | undefined;
  let pendingSearch = false;
  let explorerSearch: (() => void) | undefined;
  function registerExplorerSearch(focus: () => void) {
    explorerSearch = focus;
    if (pendingSearch) {
      pendingSearch = false;
      focus();
    }
    return () => {
      if (explorerSearch === focus) explorerSearch = undefined;
    };
  }
  let pendingFocus = false;
  let surface!: HTMLDivElement;
  let focusSearch: (() => void) | undefined;
  const sidebar = createSidebar(() => ({
    isFocused: () => explorer?.isFocused() ?? false,
    focus: () => {
      if (explorer) explorer.focus();
      else pendingFocus = true;
    },
  }));
  const lastTerminal = createMemo(() => {
    const view = space();
    if (!view) return null;
    for (const id of view.tabMru) {
      const tab = view.tabs.find((tab) => tab.id === id);
      const path = activeTerminalCwd(tab);
      if (path) return path;
    }
    return null;
  });
  const root = createMemo(
    () => cwd() ?? lastTerminal() ?? meta()?.root ?? home(),
  );
  const statusFolder = createMemo(() => {
    const tab = active();
    const repoRoot = tab && "repoRoot" in tab ? tab.repoRoot : null;
    return cwd() ?? (repoRoot || lastTerminal());
  });
  // Git, search and authorization stay on the Space's folder; only the file
  // tree follows the terminal, and never outside that folder. /app/ may read
  // nothing without a Space folder, so it has no tree then.
  const explorerRoot = createMemo(() => meta()?.root ?? root());
  const viewRoot = createMemo(() =>
    remote && !meta()?.root
      ? null
      : explorerViewRoot(cwd() ?? lastTerminal(), meta()?.root) ??
        explorerRoot(),
  );
  const explorerActiveFile = createMemo(() => {
    const tab = active();
    return tab?.kind === "editor" || tab?.kind === "markdown" ? tab.path : null;
  });
  const hasGitTab = createMemo(
    () => !!space()?.tabs.some((tab) => "repoRoot" in tab && !!tab.repoRoot),
  );
  const repository = repositorySummary({
    native,
    remote,
    spaceId: () => meta()?.id,
    env: environment,
    root: explorerRoot,
    cwd,
    tab: active,
    hasGitTab,
    sidebar: () => {
      const view = sidebar.view();
      return view === "explorer" || view === "source-control" ? view : "other";
    },
    collapsed: sidebar.collapsed,
    decorations: () => prefs?.value?.explorerGitDecorations ?? true,
    showBranch: () => !!cwd() && blockTab(),
  });
  const repo = repository.summary;
  // Opened once per space in /app/, even while the panel is hidden (§7.3).
  if (remote) useRemoteScm(() => meta()?.id);
  if (remote)
    createEffect(
      () => meta()?.root ?? cwd() ?? null,
      () => {
        void homeDir().then((value) => {
          if (value)
            setHome({ env: undefined, path: value.replaceAll("\\", "/") });
        }).catch(() => {});
      },
    );
  createEffect(environment, (env) => {
    let current = true;
    if (remote) return;
    if (native && env) {
      const read =
        env.kind === "wsl" ? commands.wslHome(env.distro) : homeDir();
      void read
        .then((path) => {
          if (current) setHome({ env, path: path.replaceAll("\\", "/") });
        })
        .catch((error) => {
          if (current) reportError(error);
        });
    }
    return () => {
      current = false;
    };
  });
  const act = (command: WorkspaceCommand_Deserialize) => {
    void commands.workspaceCommand(command).catch(reportError);
  };
  const pane = (action: PaneAction_Deserialize) => {
    const tab = active();
    if (tab?.kind === "terminal")
      void commands.workspacePane(tab.id, action).catch(reportError);
  };
  const remoteTabs =
    remote && scopedTabs && remoteContext
      ? props.tabs?.createRemoteTabActions(
          scopedTabs,
          remoteContext,
          () => meta()?.id,
          () => (space()?.tabs ?? []).map((tab) => tab.id),
          reportError,
          () => scopedTabs.snapshot()?.version ?? null,
          () => renderedWorkspaceStamp(),
          undefined,
          () => space()?.activeTabId ?? undefined,
        )
      : undefined;
  // A Space another page hosts is not held: this one cannot show it.
  const held = remote
    ? props.tabs?.createHeldSpaces({
        spaces: () =>
          (workspace()?.spaces ?? [])
            .filter((s) => s.view === windowLabel)
            .map((s) => s.id),
        active: () => meta()?.id,
        shown: () =>
          space() && (active()?.kind === "terminal" ? "terminal" : "other"),
        answered: (id) => heldSpace(id) !== undefined,
        menuOpen: overview,
        limit: () => (narrow() ? 2 : 6),
      })
    : undefined;
  if (held) createEffect(held, (ids) => void setHeldSpaces(ids));
  // The Space the owner just chose: its terminal opens while the host switches.
  const [chosenSpace, setChosenSpace] = createSignal<string>();
  const switchRemoteSpace = (id: string) => {
    setChosenSpace(id);
    remoteTabs?.switchSpace(id);
  };
  if (remote)
    createEffect(overview, (open) => {
      if (!open) return;
      // The menu sends the switch itself.
      const press = (event: Event) => {
        const row = (event.target as Element | null)?.closest?.("[data-space-id]");
        if (row) setChosenSpace(row.getAttribute("data-space-id") ?? undefined);
      };
      document.addEventListener("pointerdown", press, true);
      return () => document.removeEventListener("pointerdown", press, true);
    });
  createEffect(
    () => meta()?.id,
    () => void setChosenSpace(undefined),
  );
  // In /app/ this reaches the scoped workspace_command, which opens editor,
  // Markdown, preview and Git graph tabs inside a granted space.
  function open(tab: OpenTab_Deserialize) {
    const id = meta()?.id;
    if (id) act({ kind: "openTab", spaceId: id, tab, activate: true });
  }
  createEffect(() => undefined, () => {
    setPreviewNavigator({
      openUrl: (url) => {
        if (!isAllowedPreviewUrl(url)) return false;
        const id = meta()?.id;
        if (!id) return false;
        open({ kind: "preview", url });
        return true;
      },
    });
    onCleanup(() => setPreviewNavigator(null));
  });
  function terminal(blocks = false, privateTab = false) {
    if (remote) {
      remoteTabs?.newTab(
        privateTab ? "private" : blocks ? "blocks" : "terminal",
      );
      return;
    }
    open({ kind: "terminal", cwd: root(), blocks, private: privateTab });
  }
  // A folder picked on an SSH server opens as a new space there.
  setSshFolderHandler(async (host, path) => {
    const env = { kind: "ssh", host } as const;
    const root = await commands.workspaceAuthorize(path, env);
    await commands.workspaceCommand({
      kind: "createSpace",
      name: `${folderName(root)} (${host})`,
      root,
      env,
    });
  });

  function openFolder() {
    if (remote) {
      const id = meta()?.id;
      const start = meta()?.root ?? root();
      if (!id || !start) return;
      void import("@/features/web-remote/folderPickerStore")
        .then((m) => m.pickRemoteFolder(id, start))
        .then(async (picked) => {
          if (!picked) return;
          const space = workspace()?.spaces.find((s) => s.id === id);
          await commands.workspaceCommand({
            kind: "setSpaceRoot",
            spaceId: id,
            root: picked,
          });
          const folderName = pathBasename(picked, IS_WINDOWS) || picked;
          if (space && /^(Space \d+|Default)$/.test(space.name)) {
            await commands.workspaceCommand({
              kind: "renameSpace",
              spaceId: id,
              name: folderName,
            });
          }
          const tab = active();
          if (tab?.kind !== "terminal" || activeTerminalCwd(tab) !== picked) {
            open({ kind: "terminal", cwd: picked, blocks: false, private: false });
          }
        })
        .catch(reportError);
      return;
    }
    void import("@/features/web-remote/nativeAdmin")
      .then((m) => m.workspacePickFolder(root() ?? null))
      .then(async (picked) => {
        if (!picked) return;
        await commands.workspaceAuthorize(picked, null);
        const id = meta()?.id;
        if (id) {
          const space = workspace()?.spaces.find((s) => s.id === id);
          await commands.workspaceCommand({
            kind: "setSpaceRoot",
            spaceId: id,
            root: picked,
          });
          const folderName = pathBasename(picked, IS_WINDOWS) || picked;
          if (space && /^(Space \d+|Default)$/.test(space.name)) {
            await commands.workspaceCommand({
              kind: "renameSpace",
              spaceId: id,
              name: folderName,
            });
          }
        }
        const tab = active();
        if (tab?.kind !== "terminal" || activeTerminalCwd(tab) !== picked) {
          open({ kind: "terminal", cwd: picked, blocks: false, private: false });
        }
      })
      .catch(reportError);
  }

  function openFolderAsSpace() {
    if (remote) {
      const id = meta()?.id;
      const start = meta()?.root ?? root();
      if (!id || !start) return;
      void import("@/features/web-remote/folderPickerStore")
        .then((m) => m.pickRemoteFolder(id, start))
        .then((picked) => {
          if (!picked) return;
          act({
            kind: "createSpace",
            name: folderSpaceName(picked, workspace()?.spaces ?? []),
            root: picked,
            env: { kind: "local" },
          });
        })
        .catch(reportError);
      return;
    }
    void import("@/features/web-remote/nativeAdmin")
      .then((m) => m.workspacePickFolder(root() ?? null))
      .then((picked) => {
        if (!picked) return;
        act({
          kind: "createSpace",
          name: folderSpaceName(picked, workspace()?.spaces ?? []),
          root: picked,
          env: { kind: "local" },
        });
      })
      .catch(reportError);
  }
  function activateAgent(tabId: number, leafId: number) {
    void commands
      .workspaceCommand({ kind: "focusTab", tabId })
      .then(() => commands.workspacePane(tabId, { kind: "focus", leafId }))
      .catch(reportError);
  }
  const { close } = createWindowLifecycle({
    spaceGone: props.spaceWindowId ? () => !!workspace() && meta()?.view !== windowLabel : undefined,
    disposeLeaves: (ids) => terminalFeature?.dispose(ids),
    activeTab: active,
    root,
    agents: () => entities?.value,
    visiblePaneIds: () =>
      [...visible].flatMap(([id, leaves]) => (cards.rect(id) ? leaves : [])),
    activateAgent: (notification) => {
      if (notification.tabId != null)
        activateAgent(notification.tabId, notification.leafId);
    },
  });
  async function removeSpace(spaceId: string, confirmed: boolean) {
    try {
      await commands.workspaceCommand(
        { kind: "removeSpace", spaceId, confirmed } as never,
      );
    } catch (error) {
      const { code, message } = error as { code?: string; message?: string };
      if (code !== "confirmation_required") return reportError(error);
      setPendingSpace({ id: spaceId, tabs: Number.parseInt(message ?? "", 10) });
    }
  }
  // Remote mode never calls the native close planner: tab closes go through
  // POST /api/tabs; space removal goes through the scoped workspace_command.
  async function requestClose(target: CloseTarget) {
    if (!remote) return void close.request(target);
    if (target.kind === "space") return removeSpace(target.spaceId, false);
    const group = target.kind === "group";
    const ids = closeIds(target);
    const tabOf = (id: number) => panels().find((t) => t.id === id);
    const asks: number[] = [];
    // The host closes a main tab at once; the rest go one by one.
    for (const id of group ? ids.slice(0, 1) : ids) {
      const quiet =
        remotePrefs?.value?.confirmCloseRunningTerminal === false &&
        (group ? ids : [id]).every((each) => {
          const tab = tabOf(each);
          return group
            ? !(tab?.kind === "editor" && tab.dirty)
            : tab?.kind === "terminal";
        });
      try {
        await remoteTabs?.closeTab(id, quiet, group);
      } catch (error) {
        if (
          (error as { code?: unknown } | null)?.code !== "confirmation_required"
        )
          return reportError(error);
        asks.push(id);
      }
    }
    if (asks.length) setPendingTabClose({ ids: group ? ids : asks, target });
  }
  /** The tabs of a page that closing `target` closes. */
  function closeIds(target: CloseTarget): number[] {
    const all = (space()?.tabs ?? []).map((tab) => tab.id);
    if (target.kind === "tab") return [target.tabId];
    if (target.kind === "group")
      return (
        space()?.tabGroups?.find((g) => g.tabs.includes(target.tabId))?.tabs ?? [
          target.tabId,
        ]
      ).slice();
    if (target.kind === "otherTabs" || target.kind === "tabsToRight") {
      // As the row shows them: on a phone it holds the tabs of every card.
      const row = cards.cardOf(target.anchorId)?.tabs ?? [];
      const at = all.indexOf(target.anchorId);
      return all.filter(
        (id, index) =>
          row.includes(id) &&
          (index > at || (index < at && target.kind === "otherTabs")),
      );
    }
    const tab = active();
    return (target.kind === "leaf" || target.kind === "exitedLeaf") &&
      tab?.kind === "terminal"
      ? [tab.id]
      : [];
  }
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
  // Until a Space entered again has sent its tabs, the ones it had show.
  const shownView = () => space() ?? heldSpace(viewedSpace() ?? "");
  const cards = createCardLayout(
    () => {
      const id = shownTabId();
      if (id == null) return;
      return mainTabCards(shownView()?.tabGroups, id, drawerMode());
    },
    () => shownTabId() ?? undefined,
  );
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
      await openFileToSide(path, line);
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
    surface.querySelector<HTMLElement>('[data-active-panel="true"]');
  function swap(direction: "left" | "right" | "up" | "down") {
    const panel = activeSurface();
    pane({
      kind: "swap",
      direction,
      bounds: panel ? capturePaneBounds(panel) : null,
    });
  }
  function zoom(delta: number) {
    const current = prefs?.value?.zoomLevel ?? 1;
    const next =
      delta === 0
        ? 1
        : Math.max(0.5, Math.min(2, Math.round((current + delta) * 100) / 100));
    if (current !== next)
      void commands
        .settingsUpdate({ zoomLevel: next }, null)
        .catch(reportError);
  }
  createEffect(
    () => prefs?.value?.zoomLevel ?? 1,
    (value) => {
      document.documentElement.style.setProperty("--app-zoom", String(value));
      return () => document.documentElement.style.removeProperty("--app-zoom");
    },
  );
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
  function cycleSpace(delta: number) {
    if (props.spaceWindowId) return;
    if (!remote) return act({ kind: "cycleSpace", step: delta > 0 ? "next" : "previous" });
    const hosted = workspace()?.spaces.filter((s) => s.view === windowLabel) ?? [];
    if (hosted.length < 2) return;
    const index = hosted.findIndex((s) => s.id === meta()?.id);
    switchRemoteSpace(hosted[(index + delta + hosted.length) % hosted.length].id);
  }
  /** The next pane of a split tab, else the next card. */
  function cyclePane(forward: boolean) {
    const tab = active();
    const card = nextCard(forward ? 1 : -1);
    if (cards.many() && card && !(tab?.kind === "terminal" && tab.tree.kind === "split"))
      return focusTab(card.activeTabId);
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
      const focus = explorerSearch ?? explorer?.focusSearch;
      if (!focus) pendingSearch = true;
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
      else focusSearch?.();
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
    "agents.togglePanel": () => toggleAgentsPanel(),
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
  async function openGitHistory(path = repository.graphPath() ?? explorerRoot()) {
    const spaceId = meta()?.id,
      env = environment();
    if (!spaceId || !path) return;
    const info = await commands.gitResolveRepo(path, env ?? null);
    if (spaceId !== meta()?.id || env !== environment()) return;
    if (!info) throw new Error("No Git repository at this path.");
    open({ kind: "gitHistory", repoRoot: info.repoRoot, branch: info.branch });
  }
  let reviewRequest = 0;
  /** The review beside the terminal; where there is no room, in front. */
  async function openReview(
    pull?: WindowEventMap["tyller:open-github-item"]["detail"],
  ) {
    const spaceId = meta()?.id;
    const path = pull?.folder ?? repository.graphPath() ?? explorerRoot();
    if (!spaceId || !path || !localSpace()) return;
    const request = ++reviewRequest;
    const info = await commands.gitResolveRepo(path, null);
    if (request !== reviewRequest || spaceId !== meta()?.id || !localSpace())
      return;
    if (!info) throw new Error("No Git repository at this path.");
    setDrawer(false);
    const { selectReviewPull } = await import("@/features/review/pullSelection");
    if (request !== reviewRequest || spaceId !== meta()?.id) return;
    const select = () =>
      selectReviewPull(pull && { ...pull, folder: info.repoRoot });
    const known = space()?.tabs.find(
      (tab) => tab.kind === "review" && tab.repoRoot === info.repoRoot,
    );
    if (known) {
      select();
      focusTab(known.id);
      return;
    }
    const current = space()?.activeTabId;
    const id = await commands.workspaceCommand({
      kind: "openTab",
      spaceId,
      tab: { kind: "review", repoRoot: info.repoRoot },
      activate: false,
    });
    if (id == null || request !== reviewRequest || spaceId !== meta()?.id) return;
    select();
    if (window.innerWidth >= 900 && current != null) {
      if (cards.many()) await joinCard(id, nextCard());
      else await splitTab(id, "right", current);
    }
    focusTab(id);
  }
  const onPullReview = (event: WindowEventMap["tyller:open-github-item"]) => {
    void openReview(event.detail).catch(reportError);
  };
  window.addEventListener("tyller:open-github-item", onPullReview);
  onCleanup(() => {
    reviewRequest++;
    window.removeEventListener("tyller:open-github-item", onPullReview);
  });
  function openFile(path: string, pin = false) {
    void previews.openFile(path, pin).catch(reportError);
  }
  const isMarkdownPath = (p: string) => /\.(md|markdown|mdx)$/i.test(p);
  async function openFileToSide(path: string, line?: number) {
    const existed = (space()?.tabs ?? []).some(
      (t) => t.kind === "editor" && t.path === path,
    );
    const id = await previews.openFile(path, true, undefined, {
      activate: false,
    });
    if (id == null) return;
    const current = space()?.activeTabId ?? 0;
    if (cards.many()) await joinCard(id, nextCard());
    else if (id !== current) await splitTab(id, "right", current);
    else await splitTab(id, "right");
    if (!existed && isMarkdownPath(path)) {
      void commands
        .workspaceCommand({ kind: "setMarkdownView", tabId: id, rendered: true })
        .catch(reportError);
    }
    if (line !== undefined) {
      if (id === current) paneRuntime.focusTab(id);
      paneRuntime.navigateEditor(id, line, false);
    }
  }
  function openTerminal(path: string) {
    open({ kind: "terminal", cwd: path, blocks: false, private: false });
  }
  async function pinRepository(path: string | null) {
    if (await repository.setTarget(path)) sidebar.openView("source-control");
  }
  async function canReplace(path: string, env: WorkspaceEnv | null) {
    if (remote) {
      try {
        const answer = await workspacePathOpen(env, path);
        if (answer.anotherSpace)
          toast.warning("This file is open in another Space");
        return !answer.open;
      } catch (error) {
        reportError(error);
        return false;
      }
    }
    const plans = await Promise.all(
      [false, true].map((dirty) =>
        commands.workspaceClosePlan({
          kind: "deletedPaths",
          env: env ?? { kind: "local" },
          paths: [path],
          dirty,
        }),
      ),
    );
    return plans.every((plan) => plan.closeTabIds.length === 0);
  }
  async function closeDeleted(paths: string[], env: WorkspaceEnv | null) {
    if (remote) {
      const isDeleted = (path: string) =>
        paths.some(
          (deleted) =>
            path === deleted || path.startsWith(`${deleted}/`),
        );
      const affected = (space()?.tabs ?? []).filter(
        (tab) =>
          (tab.kind === "editor" || tab.kind === "markdown") &&
          isDeleted(tab.path),
      );
      const dirty = affected.filter(
        (tab) => tab.kind === "editor" && tab.dirty,
      );
      const clean = affected.filter(
        (tab) => !(tab.kind === "editor" && tab.dirty),
      );
      for (const tab of clean) void remoteTabs?.closeTab(tab.id).catch(reportError);
      if (dirty.length > 0) {
        const ok = await new Promise<boolean>((resolve) => {
          setDeletedCloseIds(dirty.map((tab) => tab.id));
          setDeletedCloseResolver(() => resolve);
        });
        if (ok)
          for (const tab of dirty)
            void remoteTabs?.closeTab(tab.id, true).catch(reportError);
      }
      return;
    }
    const target = {
      kind: "deletedPaths",
      env: env ?? { kind: "local" },
      paths,
    } as const;
    await close.request({ ...target, dirty: false });
    await close.request({ ...target, dirty: true });
  }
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
      focused={pane.focused && pane.tab.id === active()?.id}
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
        if (pane.focused) remoteTabs?.focusTab(tabId);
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
                    explorer = handle;
                    if (handle && pendingFocus) {
                      pendingFocus = false;
                      handle.focus();
                    }
                    if (handle && pendingSearch) {
                      pendingSearch = false;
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
              localSpace() ? () => openReview().catch(reportError) : undefined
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
            agents={detectedAgents()}
            insert={(agent, text, may) =>
              insert(agent.tabId, text, agent.pane, may)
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
            onFocusSearch={() => focusSearch?.()}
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
  type PaneLeaf = { id: number };
  function paneLeaves(
    tree: import("@/core/commands").PaneNode_Serialize,
  ): PaneLeaf[] {
    if (tree.kind === "leaf") return [{ id: tree.id }];
    return tree.children.flatMap(paneLeaves);
  }
  const detectedAgents = createMemo<DetectedAgent[]>(() => {
    const id = meta()?.id;
    if (!id) return [];
    const spaceTabs = new Map(
      (space()?.tabs ?? []).map((tab) => [tab.id, tab]),
    );
    const titles = new Map(
      (space()?.tabs ?? [])
        .filter((tab) => tab.kind === "terminal" && !tab.private)
        .map((tab) => [tab.id, tab.title]),
    );
    const found = new Map<string, DetectedAgent>();
    if (remote) {
      for (const tab of scopedTabs?.snapshot()?.tabs ?? []) {
        if (tab.spaceId !== id || tab.kind !== "terminal" || !tab.agent)
          continue;
        const title = titles.get(tab.id);
        if (title === undefined) continue;
        const spaceTab = spaceTabs.get(tab.id);
        if (spaceTab?.kind !== "terminal") continue;
        const leaves = paneLeaves(spaceTab.tree);
        const kind = tab.agent.kind ?? "";
        const agentPane = tab.agent.pane;
        const pane =
          typeof agentPane === "number" &&
          leaves.some((leaf) => leaf.id === agentPane)
            ? agentPane
            : leaves.length === 1
              ? leaves[0]?.id
              : undefined;
        if (pane === undefined) continue;
        const status =
          tab.agent.silent && tab.agent.state === "idle"
            ? "running"
            : tab.agent.state;
        found.set(`${tab.id}:${pane}`, {
          tabId: tab.id,
          pane,
          title,
          name: kind ? displayAgent(kind) : "Agent",
          status,
          provider: kind || undefined,
        });
      }
    } else {
      for (const entity of Object.values(entities?.value ?? {})) {
        const { tabId, leafId, session, managed, activity } = entity;
        if (tabId == null) continue;
        const title = titles.get(tabId);
        if (title === undefined) continue;
        if (!session && !managed && !activity) continue;
        const status = managed?.pendingReview
          ? "needs-review"
          : (managed?.phase ??
            (session ? sessionStatus(session) : activity));
        if (!status) continue;
        const provider = session?.agent;
        const tab = spaceTabs.get(tabId);
        const leaves =
          tab?.kind === "terminal" ? paneLeaves(tab.tree) : [];
        const rawPane = leafId ?? managed?.leafId;
        const pane =
          rawPane != null
            ? leaves.some((leaf) => leaf.id === rawPane)
              ? rawPane
              : null
            : leaves.length === 1
              ? leaves[0]?.id
              : null;
        if (pane == null) continue;
        const key = `${tabId}:${pane}`;
        if (found.has(key) && !provider) continue;
        found.set(key, {
          tabId,
          pane,
          title,
          name: provider ? displayAgent(provider) : "Agent",
          status: String(status),
          provider,
        });
      }
    }
    return [...found.values()];
  });
  const localSpace = () => environment()?.kind === "local";
  const rulesPlace = (): RulesPlace | undefined => {
    const env = environment();
    const host = sshHost();
    return (
      env && {
        root: meta()?.root ?? null,
        env,
        canWrite: native || hasFullAccess(),
        blocked:
          host && sshHosts()[host]?.state !== "ready"
            ? `SSH host ${host} is not connected`
            : undefined,
      }
    );
  };
  const [barSlot, setBarSlot] = createSignal<HTMLElement>();
  const [panelBarSlot, setPanelBarSlot] = createSignal<HTMLElement>();
  const [heldDecisions, setHeldDecisions] = createSignal<
    Record<string, boolean | undefined>
  >({});
  function noteApprovalHold(key: string, held: boolean) {
    setHeldDecisions((previous) =>
      (previous[key] ?? false) === held
        ? previous
        : { ...previous, [key]: held },
    );
  }
  // A page may show any Space, a reloaded one often another than before, so a
  // decision waiting elsewhere is asked for here too. Another desktop window
  // asks for its own Spaces.
  const askingSpaces = createMemo(() =>
    (workspace()?.spaces ?? [])
      .filter(
        (space) =>
          !native ||
          space.id === meta()?.id ||
          (space.view ?? "main") === windowLabel,
      )
      .flatMap((space) => {
        const context = spaceContext(space);
        return context?.enabled ? [context] : [];
      }),
  );
  const [waitingSpaces, setWaitingSpaces] = createSignal<
    Record<string, number | undefined>
  >({});
  /** Every Space that may have something for the bar. The host also counts a
   * task that only says "Needs you", for which the bar has no question. */
  const barKeys = createMemo(() => {
    const held = heldDecisions();
    const waiting = waitingSpaces();
    return askingSpaces()
      .filter(
        (space) =>
          held[space.key] || waiting[space.spaceId] === space.activationEpoch,
      )
      .map((space) => space.key);
  });
  /** The one bar on screen: it has a question, of the shown Space first. */
  const shownBar = createMemo(() => {
    const held = heldDecisions();
    const asking = askingSpaces().filter((space) => held[space.key]);
    return (asking.find((space) => space.spaceId === meta()?.id) ?? asking[0])
      ?.key;
  });
  const sidebarBoard = () => {
    const board = sidebarWorkers();
    const context = panelContext();
    if (!board || !context || board.key !== context.key) return undefined;
    return { coordinator: board.coordinator, children: board.children };
  };
  const canStartWorkersForSpace = () => {
    if (!remote) return true;
    const context = panelContext();
    if (!context) return false;
    if (
      (meta() as { orchestrationManage?: boolean } | undefined)
        ?.orchestrationManage !== true
    )
      return false;
    if (!context.enabled) return true;
    return workerRights()[context.spaceId] === true;
  };
  function readEnabledEpoch(spaceId: string, before: number) {
    const view = workspace();
    const current = view?.spaces.find((s) => s.id === spaceId);
    const control = current?.orchestration;
    const bootId = view?.stamp?.bootId;
    if (
      current &&
      control?.enabled &&
      control.activationEpoch !== before &&
      bootId
    )
      return { epoch: control.activationEpoch, bootId };
    return undefined;
  }
  function waitForEpoch(
    spaceId: string,
    before: number,
  ): Promise<{ epoch: number; bootId: string }> {
    const immediate = readEnabledEpoch(spaceId, before);
    if (immediate) return Promise.resolve(immediate);
    return new Promise((resolve, reject) => {
      let done = false;
      let dispose: () => void = () => {};
      const finish = (value: { epoch: number; bootId: string }) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        dispose();
        resolve(value);
      };
      const timer = setTimeout(() => {
        if (done) return;
        done = true;
        dispose();
        reject(new Error("The Space did not turn on in time."));
      }, 5000);
      dispose = createRoot((root) => {
        createEffect(
          () => readEnabledEpoch(spaceId, before),
          (found) => {
            if (done) return;
            if (found) finish(found);
          },
        );
        return root;
      });
      if (done) dispose();
    });
  }
  async function ensureOrchestration(): Promise<{
    spaceId: string;
    bootId: string;
    activationEpoch: number;
    switched: boolean;
  }> {
    const context = panelContext();
    if (!context) throw new Error("No Space is open.");
    if (context.enabled)
      return {
        spaceId: context.spaceId,
        bootId: context.bootId,
        activationEpoch: context.activationEpoch,
        switched: false,
      };
    const control = meta()?.orchestration;
    const before = control?.activationEpoch ?? 0;
    await commands.workspaceCommand({
      kind: "setOrchestration",
      spaceId: context.spaceId,
      enabled: true,
      expectedRevision: control?.revision ?? 0,
      activationEpoch: before,
    });
    const next = await waitForEpoch(context.spaceId, before);
    return {
      spaceId: context.spaceId,
      bootId: next.bootId,
      activationEpoch: next.epoch,
      switched: true,
    };
  }
  function focusTab(tabId: number) {
    if (remote) {
      remoteTabs?.focusTab(tabId);
      return;
    }
    void commands
      .workspaceCommand({ kind: "focusTab", tabId })
      .catch(reportError);
  }
  /** Shows the tab and gives its terminal the keyboard, also when that tab is
   * on screen already or the closed panel gave the focus back elsewhere. */
  async function openTabToType(tabId: number) {
    focusTab(tabId);
    const terminals = remote
      ? await import("@/web/terminal/remoteFileDrop")
      : undefined;
    const deadline = Date.now() + 3000;
    while (space()?.activeTabId !== tabId) {
      if (Date.now() >= deadline) return;
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
    // After the pane is drawn: a hidden one refuses the focus.
    await new Promise((resolve) => setTimeout(resolve, 50));
    const tab = active();
    if (tab?.id !== tabId || tab.kind !== "terminal") return;
    if (terminals) {
      if (tab.activeLeafId != null)
        terminals.focusRemoteTerminal(tab.activeLeafId);
    } else paneRuntime.focusTab(tabId);
  }
  let startFlight: Promise<void> | undefined;
  let startRequest = { key: "", id: "" };
  function startWorkers(provider: string, command: string): Promise<void> {
    if (startFlight) return startFlight;
    const run = async () => {
      const key = `${provider}\u0000${command}\u00000`;
      if (startRequest.key !== key)
        startRequest = { key, id: newRequestId() };
      const scope = await ensureOrchestration();
      try {
        const result = await workersRequest<WorkerResult>({
          spaceId: scope.spaceId,
          bootId: scope.bootId,
          activationEpoch: scope.activationEpoch,
          kind: "startCoordinator",
          requestId: startRequest.id,
          provider,
          command,
          resume: false,
        });
        startRequest = { key: "", id: "" };
        if (result.tabId !== undefined) focusTab(result.tabId);
      } catch (error) {
        if (scope.switched) toast.error(errorMessage(error));
        throw error;
      }
    };
    const flight = run();
    startFlight = flight;
    const clear = () => {
      if (startFlight === flight) startFlight = undefined;
    };
    void flight.then(clear, clear);
    return flight;
  }
  const adoptFlights = new Map<number, Promise<void>>();
  function adopt(tabId: number, pane: number): Promise<void> {
    const existing = adoptFlights.get(tabId);
    if (existing) return existing;
    const run = async () => {
      const scope = await ensureOrchestration();
      try {
        const result = await workersRequest<WorkerResult>({
          spaceId: scope.spaceId,
          bootId: scope.bootId,
          activationEpoch: scope.activationEpoch,
          kind: "bindCoordinator",
          pane,
          enable: true,
        });
        const target = result.tabId ?? tabId;
        if (result.startText !== undefined)
          void insert(target, result.startText, pane);
        focusTab(target);
      } catch (error) {
        if (scope.switched) toast.error(errorMessage(error));
        throw error;
      }
    };
    const flight = run();
    adoptFlights.set(tabId, flight);
    const clear = () => {
      if (adoptFlights.get(tabId) === flight) adoptFlights.delete(tabId);
    };
    void flight.then(clear, clear);
    return flight;
  }
  async function insert(
    tabId: number,
    text: string,
    pane?: number,
    may?: () => boolean,
  ): Promise<boolean> {
    if (!remote) {
      return (await terminalFeature?.insert(tabId, text, pane, may)) ?? false;
    }
    if (!remoteGrant.input) {
      toast("This device has no input permission", {
        description: "Nothing was pasted.",
      });
      return false;
    }
    const tab = (space()?.tabs ?? []).find((item) => item.id === tabId);
    if (tab?.kind !== "terminal") {
      toast("Tab is gone", { description: "Nothing was pasted." });
      return false;
    }
    if (tab.private) {
      toast("Tab is private", { description: "Nothing was pasted." });
      return false;
    }
    const leaves = paneLeaves(tab.tree);
    let leaf = tab.activeLeafId;
    if (pane !== undefined) {
      if (!leaves.some((item) => item.id === pane)) {
        toast("Another pane is active", { description: "Nothing was pasted." });
        return false;
      }
      leaf = pane;
    } else if (tab.tree.kind !== "leaf") {
      toast("Another pane is active", { description: "Nothing was pasted." });
      return false;
    }
    if (leaf == null) {
      toast("Tab is gone", { description: "Nothing was pasted." });
      return false;
    }
    remoteTabs?.focusTab(tabId);
    if (tab.activeLeafId !== leaf || tab.tree.kind !== "leaf") {
      try {
        await commands.workspacePane(tabId, { kind: "focus", leafId: leaf });
      } catch (error) {
        reportError(error);
        return false;
      }
    }
    const mod = await import("@/web/terminal/remoteFileDrop");
    const deadline = Date.now() + 3000;
    let ready = false;
    let active = false;
    for (;;) {
      const current = space()?.tabs.find((item) => item.id === tabId);
      active =
        current?.kind === "terminal" &&
        current.activeLeafId === leaf &&
        space()?.activeTabId === tabId;
      if (active && mod.hasRemotePty(leaf) && mod.remoteTextReady(leaf)) {
        ready = true;
        break;
      }
      if (Date.now() >= deadline) break;
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
    if (!ready) {
      const current = space()?.tabs.find((item) => item.id === tabId);
      if (current?.kind !== "terminal") {
        toast("Tab is gone", { description: "Nothing was pasted." });
      } else if (current.private) {
        toast("Tab is private", { description: "Nothing was pasted." });
      } else if (!active) {
        toast("Another pane is active", { description: "Nothing was pasted." });
      } else if (!mod.remoteTextReady(leaf)) {
        toast("This terminal is not ready for text.", {
          description: "Nothing was pasted.",
        });
      } else {
        toast("Another pane is active", { description: "Nothing was pasted." });
      }
      return false;
    }
    if (may && !may()) return false;
    if (!mod.pasteRemoteCommand(leaf, text)) {
      toast("This terminal is not ready for text.", {
        description: "Nothing was pasted.",
      });
      return false;
    }
    return true;
  }
  async function setApprovalMode(mode: "ask" | "always"): Promise<void> {
    const scope = await ensureOrchestration();
    try {
      await workersRequest<WorkerResult>({
        spaceId: scope.spaceId,
        bootId: scope.bootId,
        activationEpoch: scope.activationEpoch,
        kind: "setApproval",
        mode,
      });
    } catch (error) {
      if (scope.switched) toast.error(errorMessage(error));
      throw error;
    }
  }
  const renderSidebarView = (view: SidebarView) => view === "diagrams" ? (
    <Loading>
      <Show when={meta()?.id} keyed>
        {(_spaceId) => (
          <DiagramPanel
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
        adopt={
          localSpace() && canManageWorkers()
            ? (tabId, pane) => adopt(tabId, pane)
            : undefined
        }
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
      tabs={view.tabs()}
      groups={view.groups?.()}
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
          ref={surface}
          data-terminal-stack=""
          data-cards={drawerMode() ? "phone" : ""}
          class="relative min-h-0 flex-1"
        >
          <div
            data-terminal-area=""
            aria-hidden="true"
            class={[
              "zoom-exempt pointer-events-none absolute inset-0 overflow-hidden",
              !panels().some(
                (tab) => tab.kind === "terminal" && cards.rect(tab.id),
              ) && "opacity-0",
            ]}
          />
          <For each={panels()} keyed={(tab) => tab.id}>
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
  createEffect(
    () => meta()?.id,
    () => {
      setDrawer(false);
    },
  );
  const panelColumn = usePanelColumn();
  const panelOpen = () =>
    panelKind() !== undefined && panelContext() !== undefined;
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
                      send={panelSend}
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
  const panelView = () => {
    const kind = panelKind();
    const context = panelContext();
    if (!kind || !context) return null;
    return (
      <Show keyed when={`${kind}:${context.key}`}>
        {(_key: string) => {
          const current = panelContext();
          if (!current) return null;
          if (kind === "agents")
            return (
              <div class="agents-ui contents">
                <Loading>
                  <WorkerPanel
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
                    activePane={activeTerminal()?.activeLeafId}
                    onOpenFile={(path) => openFile(path, true)}
                    rules={rulesPlace()}
                    send={panelSend}
                    focus={(tabId) => void openTabToType(tabId)}
                    insert={(tabId, text) => void insert(tabId, text)}
                    agents={localSpace() ? detectedAgents() : []}
                    start={startWorkers}
                    adopt={adopt}
                    setApprovalMode={setApprovalMode}
                    close={closePanel}
                    openRun={openRun()}
                    barInPanel={panelCovers()}
                  />
                </Loading>
              </div>
            );
          const spaceId = meta()?.id;
          if (!spaceId) return null;
          return (
            <Loading>
              <div class="agents-ui contents">
                <UsagePanel
                  spaceId={spaceId}
                  remote={remote}
                  close={closePanel}
                  request={
                    ((id, action) =>
                      invoke<UsageSnapshot>("agent_usage_snapshot", {
                        request: { spaceId: id, action },
                      })) satisfies UsagePanelProps["request"]
                  }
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
            focusSearch = fn;
          }}
          agentsButton={(compact) => (
            <Show
              when={panelContext()}
              fallback={
                <Show when={meta()}>
                  <AgentsButton
                    compact={compact}
                    open={panelKind() === "agents"}
                    toggle={toggleAgentsPanel}
                  />
                </Show>
              }
            >
              {(context) => (
                <AgentsButton
                  compact={compact}
                  open={panelKind() === "agents"}
                  on={context().enabled}
                  key={context().key}
                  spaceId={context().spaceId}
                  activationEpoch={context().activationEpoch}
                  bootId={context().bootId}
                  toggle={toggleAgentsPanel}
                  send={(request) =>
                    workersRequest<{ waiting?: number }>(request)
                  }
                />
              )}
            </Show>
          )}
          spaceSwitcher={
            <SpaceSwitcher
              open={overview()}
              moveRequest={moveRequest()}
              takenSpace={takenSpace()}
              clearMoveRequest={() => setMoveRequest(undefined)}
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
      <Show when={!zen()}>
        <StatusBar
          compact={drawerMode()}
          spaceName={meta()?.name}
          cwd={statusFolder()}
          explorerFolder={viewRoot()}
          filePath={filePath(active())}
          diagnostics={paneRuntime.editor()?.diagnostics?.()}
          onOpenProblems={() => sidebar.openView("problems")}
          onOpenSourceControl={() => sidebar.openView("source-control")}
          lspStatus={
            <Show when={active()?.kind === "editor"}>
              <Loading>
                <LspStatusPill filePath={filePath(active())} />
              </Loading>
            </Show>
          }
          home={home()}
          environment={meta()?.env}
          onWorkspaceChange={(env) => {
            const id = meta()?.id;
            if (id)
              void commands
                .workspaceSwitchEnvironment(id, env)
                .then((ids) => {
                  terminalFeature?.dispose(ids);
                  return env.kind === "wsl"
                    ? commands.settingsUpdate(
                        { lastWslDistro: env.distro },
                        null,
                      )
                    : null;
                })
                .catch(reportError);
          }}
          onCd={(path) => {
            const terminal = paneRuntime.terminal();
            if (terminal?.cd) void runPaneAction(() => terminal.cd?.(path));
          }}
          privateActive={
            active()?.kind === "terminal" &&
            (active() as Extract<Tab_Serialize, { kind: "terminal" }>).private
          }
          spaceId={meta()?.id}
          sshItems={
            <Loading>
              <SshStatusItems />
            </Loading>
          }
          showResources={dyPrefs().statusBarResourceUsage}
          showHidden={prefs?.value?.showHidden}
          remoteAccess={
            native || remote ? (
              <>
                {native ? (
                  <Loading>
                    <RemoteAccessPill
                      bridge={remoteAccessBridge}
                      spaces={workspace()?.spaces}
                    />
                  </Loading>
                ) : (
                  <Loading>
                    <RemoteStatusControls />
                  </Loading>
                )}
                <button
                  type="button"
                  aria-expanded={panelKind() === "usage" ? "true" : "false"}
                  onClick={toggleUsagePanel}
                  class="inline-flex h-5 shrink-0 items-center rounded-md border border-koma-border bg-koma-bg px-1.5 text-[11px] text-koma-fg hover:bg-koma-hover focus-visible:outline focus-visible:outline-1 focus-visible:outline-koma-accent"
                >
                  Usage
                </button>
              </>
            ) : undefined
          }
          scmSummary={
            !dyPrefs().statusBarGitBranch
              ? null
              : remote
                ? remoteScmSummarySignal()
                : (repo() ?? null)
          }
          gitReadOnly={false}
          devServers={meta()?.id ? (devServers().get(meta()!.id) ?? []) : []}
          onOpenDevUrl={(url) => open({ kind: "preview", url })}
          onError={reportError}
        />
      </Show>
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
          <div class="fixed inset-0 z-50 bg-background">
            <Loading>
              <RemoteSettings
                initialTab={tab}
                onClose={() => {
                  location.hash = "";
                }}
              />
            </Loading>
          </div>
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
            onCancel={() => transferAbort?.abort()}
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
              switchSpace={(spaceId) => {
                const target = workspace()?.spaces.find((s) => s.id === spaceId);
                if ((target?.view ?? "main") !== windowLabel) setMoveRequest(spaceId);
                else if (remote && remoteTabs) switchRemoteSpace(spaceId);
                else act({ kind: "switchSpace", spaceId });
              }}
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
                    <p class="text-sm text-muted-foreground">Loading agents…</p>
                  }
                >
                  <AgentLauncher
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
                      closeLauncher();
                    }}
                    onManageAgents={() => {
                      closeLauncher();
                      settings("cli-agents");
                    }}
                    onStartWorkers={async (provider, command) => {
                      await startWorkers(provider, command);
                      closeLauncher();
                    }}
                    canStartWorkers={canStartWorkersForSpace()}
                  />
                </Loading>
              )}
            </Show>
          );
          return launch.anchor ? (
            <Loading>
              <AgentLauncherPopover
                anchor={launch.anchor}
                label="Launch agents"
                offset={6}
                class="w-[340px] max-w-[calc(100vw-16px)] gap-0 overflow-hidden rounded-lg p-1.5"
                onClose={closeLauncher}
              >
                {content()}
              </AgentLauncherPopover>
            </Loading>
          ) : (
            <Dialog title="Launch agents" onDismiss={closeLauncher}>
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
      <CloseDialog
        plan={close.pending()}
        tabs={panels()}
        spaces={workspace()?.spaces}
        onCancel={() => {
          close.cancel();
        }}
        onConfirm={async (optOut) => {
          await close.confirm(optOut);
        }}
      />
      <Show when={pendingSpace()} keyed>
        {(pending) => (
          <Prompt
            plan={{
              target: { kind: "space", spaceId: pending.id },
              closeTabIds: Array.from({ length: pending.tabs }, (_, i) => i),
              leafIds: [],
              dirtyTabIds: [],
              busyLeafIds: [],
              affectedSpaceIds: [],
              closeWindow: false,
            }}
            tabs={[]}
            spaces={workspace()?.spaces}
            onCancel={() => setPendingSpace(null)}
            onConfirm={async () => {
              setPendingSpace(null);
              await removeSpace(pending.id, true);
            }}
          />
        )}
      </Show>
      <Show when={pendingTabClose()}>
        {(() => {
          const { ids, target } = pendingTabClose()!;
          const group = target.kind === "group";
          const files = ids.filter((id) => {
            const tab = panels().find((t) => t.id === id);
            return group || ids.length > 1
              ? tab?.kind === "editor" && tab.dirty
              : tab?.kind !== "terminal";
          });
          const plan: ClosePlan = {
            target,
            closeTabIds: ids,
            leafIds: [],
            dirtyTabIds: files,
            // The host does not say which of a main tab run something.
            busyLeafIds: group
              ? files.length
                ? []
                : [ids[0]]
              : ids.filter((id) => !files.includes(id)),
            affectedSpaceIds: [],
            closeWindow: false,
          };
          return (
            <Prompt
              plan={plan}
              tabs={panels()}
              onCancel={() => setPendingTabClose(null)}
              onConfirm={async (optOut) => {
                setPendingTabClose(null);
                if (optOut) {
                  try {
                    await commands.settingsUpdate(
                      { confirmCloseRunningTerminal: false },
                      true,
                    );
                  } catch (error) {
                    console.error("close-confirmation opt-out failed", error);
                  }
                }
                for (const id of group ? ids.slice(0, 1) : ids)
                  void remoteTabs?.closeTab(id, true, group).catch(reportError);
              }}
            />
          );
        })()}
      </Show>
      <Show when={deletedCloseResolver()}>
        {(() => {
          const ids = deletedCloseIds();
          const plan: ClosePlan = {
            target: {
              kind: "deletedPaths",
              env: environment() ?? { kind: "local" },
              paths: [],
              dirty: false,
            },
            closeTabIds: ids,
            leafIds: [],
            dirtyTabIds: ids,
            busyLeafIds: [],
            affectedSpaceIds: [],
            closeWindow: false,
          };
          return (
            <Prompt
              plan={plan}
              tabs={panels()}
              onCancel={() => {
                deletedCloseResolver()?.(false);
                setDeletedCloseResolver(null);
                setDeletedCloseIds([]);
              }}
              onConfirm={async () => {
                deletedCloseResolver()?.(true);
                setDeletedCloseResolver(null);
                setDeletedCloseIds([]);
              }}
            />
          );
        })()}
      </Show>
    </div>
  );
  return (
    <LspProvider
      native={native || remote}
      settings={(native ? prefs?.value : remotePrefs?.value) ?? undefined}
      environment={environment()}
    >
      {shell()}
    </LspProvider>
  );
}
