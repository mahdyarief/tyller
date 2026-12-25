import type { AppCards } from "@/app/appCards";
import { listShells, remoteShellLoader } from "@/features/terminal/lib/shells";
import { welcomeOpen } from "@/app/welcomeSeen";
import {
  type CloseTarget,
  commands,
  type ShellInfo,
  type Settings_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { useStateStreamToken } from "@/core/state";
import { createAgentDecisionReadiness } from "@/features/agents";
import { reportBrowserBellFocus } from "@/features/agents/lib/notify";
import { activeTerminalCwd } from "@/features/input-bar";
import { sshHosts, sshReadyEpochs } from "@/features/ssh/connections";
import { invoke } from "@tauri-apps/api/core";
import { createEffect, createMemo, createSignal } from "solid-js";

/** The home folder, dialogs, shells and the other state the rest shares. */
export function createAppState(app: AppCards) {
  const {
    active,
    remote,
    environment,
    workspaceAvailable,
    entities,
    summary,
    workspace,
    native,
    prefs,
    remotePrefs,
    props,
    decisions,
    sshHost,
    refs,
  } = app;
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
  function registerExplorerSearch(focus: () => void) {
    refs.explorerSearch = focus;
    if (refs.pendingSearch) {
      refs.pendingSearch = false;
      focus();
    }
    return () => {
      if (refs.explorerSearch === focus) refs.explorerSearch = undefined;
    };
  }
  return {
    cwd,
    home,
    blockTab,
    setHome,
    overview,
    visible,
    setPendingSpace,
    setPendingTabClose,
    onDevServer,
    setDialog,
    setOverview,
    setZen,
    setPalette,
    setDeletedCloseIds,
    setDeletedCloseResolver,
    launchAgents,
    registerExplorerSearch,
    agentLaunchDialog,
    shells,
    activeTerminal,
    zen,
    devServers,
    tool,
    setTool,
    palette,
    setMoveRequest,
    setWelcomeClosedAt,
    dialog,
    welcome,
    welcomeHost,
    pendingSpace,
    pendingTabClose,
    deletedCloseResolver,
    deletedCloseIds,
    moveRequest,
    takenSpace,
  };
}

export type AppState = AppCards & ReturnType<typeof createAppState>;
