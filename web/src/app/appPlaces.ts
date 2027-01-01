import type { AppState } from "@/app/appState";
import { reportError } from "@/app/close";
import { repositorySummary } from "@/app/repositorySummary";
import {
  commands,
  type OpenTab_Deserialize,
  type PaneAction_Deserialize,
  renderedWorkspaceStamp,
  type WorkspaceCommand_Deserialize,
} from "@/core/commands";
import { explorerViewRoot } from "@/features/explorer/lib/cwdFollow";
import { activeTerminalCwd } from "@/features/input-bar";
import { setPreviewNavigator } from "@/features/preview/lib/navigator";
import { isAllowedPreviewUrl } from "@/features/preview/lib/previewUrl";
import { createSidebar } from "@/features/sidebar";
import { folderName, setSshFolderHandler } from "@/features/ssh/connections";
import { useRemoteScm } from "@/features/web-remote/remoteScm";
import { homeDir } from "@tauri-apps/api/path";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";

/** The sidebar, the folders of the Space, and the tabs a page asks the host for. */
export function createAppPlaces(app: AppState) {
  const {
    space,
    cwd,
    meta,
    home,
    active,
    remote,
    native,
    environment,
    prefs,
    blockTab,
    setHome,
    scopedTabs,
    remoteContext,
    props,
    workspace,
    windowLabel,
    heldSpace,
    overview,
    narrow,
    setHeldSpaces,
    refs,
    later,
    uncover,
  } = app;
  later.open = open;
  const sidebar = createSidebar(
    () => ({
      isFocused: () => refs.explorer?.isFocused() ?? false,
      focus: () => {
        if (refs.explorer) refs.explorer.focus();
        else refs.pendingFocus = true;
      },
    }),
    () => !!app.agentsContext(),
  );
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
  later.root = root;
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
  later.pane = pane;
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
  later.remoteTabs = remoteTabs;
  const held = remote
    ? props.tabs?.createHeldSpaces({
        spaces: () =>
          (workspace()?.spaces ?? [])
            // Prefetch locally hosted Spaces. Subscribe to others on demand.
            .filter((s) => overview() || s.id === meta()?.id || s.view === windowLabel)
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
    if (!id) return;
    uncover();
    act({ kind: "openTab", spaceId: id, tab, activate: true });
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
      uncover();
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
  return {
    root,
    open,
    act,
    remoteTabs,
    viewRoot,
    explorerRoot,
    pane,
    switchRemoteSpace,
    terminal,
    sidebar,
    repository,
    chosenSpace,
    explorerActiveFile,
    repo,
    statusFolder,
  };
}

export type AppPlaces = AppState & ReturnType<typeof createAppPlaces>;
