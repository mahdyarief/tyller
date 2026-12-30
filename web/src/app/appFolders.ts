import type { AppPlaces } from "@/app/appPlaces";
import { workView } from "@/app/appWorkNotices";
import { reportError } from "@/app/close";
import { createWindowLifecycle } from "@/app/windowLifecycle";
import { type CloseTarget, commands } from "@/core/commands";
import { pathBasename } from "@/core/pathParent";
import { IS_WINDOWS } from "@/core/platform";
import { workNotices } from "@/features/agents/workNotices";
import { activeTerminalCwd } from "@/features/input-bar";
import { folderSpaceName } from "@/features/spaces/lib/folderSpaceName";

/** Opening a folder, and closing tabs and Spaces. */
export function createAppFolders(app: AppPlaces) {
  const {
    remote,
    meta,
    root,
    workspace,
    active,
    open,
    act,
    props,
    windowLabel,
    entities,
    visible,
    setPendingSpace,
    remotePrefs,
    remoteTabs,
    setPendingTabClose,
    space,
    later,
    summary,
  } = app;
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
    disposeLeaves: (ids) => later.terminalFeature?.dispose(ids),
    activeTab: active,
    root,
    agents: () => entities?.value,
    visiblePaneIds: () =>
      [...visible].flatMap(([id, leaves]) => (later.cards.rect(id) ? leaves : [])),
    activateAgent: (notification) => {
      if (notification.tabId != null)
        activateAgent(notification.tabId, notification.leafId);
      const row = summary?.value?.work?.find(
        ({ id, at }) => id === notification.id && at === notification.at,
      );
      if (row) workNotices.open?.(row);
    },
    work: () => workView(app),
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
    const tabOf = (id: number) => later.panels().find((t) => t.id === id);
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
      const row = later.cards.cardOf(target.anchorId)?.tabs ?? [];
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
  return {
    close,
    requestClose,
    activateAgent,
    openFolder,
    openFolderAsSpace,
    removeSpace,
  };
}

export type AppFolders = AppPlaces & ReturnType<typeof createAppFolders>;
