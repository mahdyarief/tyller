import { commands } from "@/core/commands";
import { hostRevealPath, revealLabel } from "@/core/desktopPaths";
import { errorMessage } from "@/core/errorMessage";
import { parentDir, relativePathForCopy } from "@/core/pathParent";
import { writeClipboardText } from "@/core/textClipboard";
import { IS_MAC, isPrimaryModifierPressed } from "@/core/platform";
import { downloadMenuItem, isZipPath, showsUploadItems, uploadTargetDir } from "@/features/explorer/lib/transferMenu";
import { isLiveServerPage } from "@/features/live-server/liveServer";
import { invoke } from "@tauri-apps/api/core";
import type { MenuAction } from "@/ui/menu-items";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { ExplorerProps } from "./ExplorerTree";
import type { createExplorerState } from "./explorerState";
import type { createExplorerOperations } from "./explorerOperations";
import type { Target, Context } from "./explorerScope";

export function createExplorerMenu(props: ExplorerProps, state: ReturnType<typeof createExplorerState>, operations: ReturnType<typeof createExplorerOperations>) {
  const { enabled, rowId, selected, select, setConfirmDelete, setContext, setContextOpen, reportError, windows, root, workspace, perform, setSelectWhenListed, remote, confirmDelete, explorer, beginCreate, setEdit, refresh, isDirectory, edit, contextOpen, anchor, tree, destinationDir, expanded, expand, scrollTo } = state;
  const { copy, copyFiles, paste } = operations;

  function openContext(
    event: MouseEvent | KeyboardEvent,
    target: Target | null,
    searchResult = false,
  ) {
    event.preventDefault();
    if (!enabled()) return;
    const trigger =
      searchResult && event.currentTarget instanceof HTMLElement
        ? event.currentTarget
        : state.viewport;
    const row =
      !searchResult && target
        ? document.getElementById(rowId(target.path))
        : undefined;
    const rect = (row ?? trigger)?.getBoundingClientRect();
    const point =
      "clientX" in event && (event.clientX !== 0 || event.clientY !== 0)
        ? { x: event.clientX, y: event.clientY }
        : {
            x: rect?.left ?? 0,
            y: (row || searchResult ? rect?.bottom : rect?.top) ?? 0,
          };
    const next =
      target && !searchResult && selected().has(target.path)
        ? [...selected()]
        : target
          ? [target.path]
          : [];
    if (target && !searchResult && next.length === 1) select(target.path);
    setConfirmDelete(false);
    setContext({
      anchor: {
        ...point,
        trigger,
        initialFocus: event instanceof KeyboardEvent ? "first" : undefined,
      },
      target,
      paths: next,
      search: searchResult,
    });
    setContextOpen(true);
  }

  function clipboard(text: string) {
    // Not through perform(), which is silent while the folder is not live.
    void writeClipboardText(text).catch((error) =>
      reportError(`Could not copy path: ${errorMessage(error)}`),
    );
  }

  let uploadInput: HTMLInputElement | undefined;
  let folderInput: HTMLInputElement | undefined;
  function duplicateSelected(menu: Context) {
    if (menu.paths.length !== 1) return;
    const source = menu.paths[0];
    const dest = parentDir(source, windows, root());
    copy([source], dest, true);
  }
  function extractSelected(path: string) {
    if (workspace?.kind === "ssh") {
      reportError("Extract is not available on SSH until the backend supports it");
      return;
    }
    perform(
      async () => {
        const folder = await invoke<string>("explorer_extract_zip", {
          archive: path,
          root: root(),
          workspace: workspace ?? null,
        });
        setSelectWhenListed([folder]);
      },
      "Extract failed",
    );
  }
  function triggerUpload(menu: Context, kind: "files" | "folder" = "files") {
    const targetPath = menu.target ? { path: menu.target.path, isDir: menu.target.directory } : null;
    const dest = uploadTargetDir(root(), targetPath, (p, r) => parentDir(p, windows, r));
    if (!dest) return;
    const input = kind === "folder" ? folderInput : uploadInput;
    if (!input) return;
    input.dataset.dest = dest;
    input.click();
  }

  function menuActions(menu: Context): MenuAction[] {
    const target = menu.target ?? { path: root(), directory: true };
    const { path, directory } = target;
    const actions: MenuAction[] = [];
    const item = (
      label: string,
      select: () => void,
      opts?: { shortcut?: string; disabled?: boolean },
    ) => actions.push({ label, select, shortcut: opts?.shortcut, disabled: opts?.disabled });
    const separator = (label: string) => {
      if (actions.length) actions.push({ label, kind: "separator" });
    };
    if (menu.search) {
      const searchPath = menu.target?.path ?? path;
      const searchDir = menu.target?.directory ?? directory;
      if (!searchDir) item("Open", () => props.onOpenFile(searchPath));
      if (!searchDir && props.onOpenFileToSide)
        item("Open to the Side", () => props.onOpenFileToSide?.(searchPath));
      if (searchDir && props.onRevealInTerminal)
        item("Open in Terminal", () => props.onRevealInTerminal?.(searchPath));
      if (searchDir && props.onOpenInSourceControl)
        item("Open in Source Control", () => props.onOpenInSourceControl?.(searchPath));
      if (searchDir && props.onOpenGitHistory)
        item("Open Git History", () => props.onOpenGitHistory?.(searchPath));
      if (!remote) {
        const revealPath = hostRevealPath(searchPath, workspace);
        if (revealPath)
          item(revealLabel, () =>
            perform(() => revealItemInDir(revealPath), "Could not reveal path"),
          );
      }
      separator("Copy paths");
      item("Copy Path", () => clipboard(searchPath));
      return actions;
    }
    const destination = directory ? path : parentDir(path, windows, root());

    if (menu.paths.length > 1 && menu.target) {
      if (props.transfer)
        item("Download as zip", () => {
          void props
            .transfer!.downloadZip([...menu.paths])
            .catch((error) => reportError(error));
        });
      separator("File operations");
      item("Copy", () => copyFiles(menu.paths), { shortcut: IS_MAC ? "⌘C" : "Ctrl+C" });
      separator("Delete");
      actions.push({
        id: "delete",
        destructive: true,
        label: confirmDelete()
          ? "Click again to confirm"
          : `Delete ${menu.paths.length} items`,
        keepOpen: !confirmDelete(),
        select() {
          if (!confirmDelete()) {
            setConfirmDelete(true);
            return;
          }
          perform(async (id) => {
            const result = await commands.explorerDelete(id, menu.paths);
            if (result.deleted.length)
              props.onPathsDeleted?.(result.deleted, workspace);
            if (result.failed && explorer.isCurrent(id))
              reportError(
                `Could not delete ${result.failed} item${result.failed === 1 ? "" : "s"}`,
              );
          }, "Delete failed");
        },
      });
      return actions;
    }

    if (menu.target) {
      if (!directory) item("Open", () => props.onOpenFile(path, !menu.search));
      if (!directory && props.onOpenFileToSide)
        item("Open to the Side", () => props.onOpenFileToSide?.(path));
      if (directory && props.onRevealInTerminal)
        item("Open in Terminal", () => props.onRevealInTerminal?.(path));
      if (directory && props.onOpenInSourceControl)
        item("Open in Source Control", () => props.onOpenInSourceControl?.(path));
      if (directory && props.onOpenGitHistory)
        item("Open Git History", () => props.onOpenGitHistory?.(path));
      if (props.onServeLive && (directory || isLiveServerPage(path)))
        item("Serve with Live Server", () => props.onServeLive?.(path));

      if (props.transfer && showsUploadItems(remote, { path, isDir: directory })) {
        item("Upload files…", () => triggerUpload(menu, "files"));
      }
      if (props.transfer && showsUploadItems(remote, { path, isDir: directory }))
        item("Upload folder…", () => triggerUpload(menu, "folder"));
      if (props.transfer && downloadMenuItem(remote, { path, isDir: directory }, false)) {
        item(directory ? "Download as zip" : "Download", () => {
          const t = props.transfer!;
          if (directory) void t.downloadZip([path]).catch((e) => reportError(e));
          else void t.downloadFile(path).catch((e) => reportError(e));
        });
      }
      if (!directory && isZipPath(path))
        item("Extract Here", () => extractSelected(path));
      if (!remote) {
        const revealPath = hostRevealPath(path, workspace);
        if (revealPath)
          item(revealLabel, () =>
            perform(() => revealItemInDir(revealPath), "Could not reveal path"),
          );
      }

      separator("File operations");
      item("New File", () => beginCreate(destination, false));
      item("New Folder", () => beginCreate(destination, true));
      item("Copy", () => copyFiles(menu.paths), { shortcut: IS_MAC ? "⌘C" : "Ctrl+C" });
      item("Paste", () => paste(menu.target ? destination : null), { shortcut: IS_MAC ? "⌘V" : "Ctrl+V" });

      separator("Copy paths");
      item("Copy Path", () => clipboard(path));
      item("Copy Relative Path", () =>
        // Known here: a browser may refuse a copy that first waits for the host.
        clipboard(relativePathForCopy(root(), path)),
      );

      separator("Rename actions");
      item("Rename", () => setEdit({ path, kind: "rename" }), { shortcut: "F2" });
      item("Duplicate", () => duplicateSelected(menu));
      separator("Delete");
      actions.push({
        id: "delete",
        destructive: true,
        label: confirmDelete() ? "Click again to confirm" : "Delete",
        keepOpen: !confirmDelete(),
        select() {
          if (!confirmDelete()) {
            setConfirmDelete(true);
            return;
          }
          perform(async (id) => {
            const result = await commands.explorerDelete(id, menu.paths);
            if (result.deleted.length)
              props.onPathsDeleted?.(result.deleted, workspace);
            if (result.failed && explorer.isCurrent(id))
              reportError(
                `Could not delete ${result.failed} item${result.failed === 1 ? "" : "s"}`,
              );
          }, "Delete failed");
        },
      });
      return actions;
    }

    if (props.onPickFolder) item("Open Folder…", () => props.onPickFolder?.());
    if (root() && props.onRevealInTerminal)
      item("Open in Terminal", () => props.onRevealInTerminal?.(root()));
    if (root() && props.onOpenInSourceControl)
      item("Open in Source Control", () => props.onOpenInSourceControl?.(root()));
    if (root() && props.onOpenGitHistory)
      item("Open Git History", () => props.onOpenGitHistory?.(root()));
    if (root() && props.onServeLive) item("Serve with Live Server", () => props.onServeLive?.(root()));
    if (root() && props.transfer && showsUploadItems(remote, null)) {
      item("Upload files…", () => triggerUpload(menu, "files"));
      item("Upload folder…", () => triggerUpload(menu, "folder"));
    }
    if (root() && !remote) {
      const revealPath = hostRevealPath(root(), workspace);
      if (revealPath)
        item(revealLabel, () =>
          perform(() => revealItemInDir(revealPath), "Could not reveal path"),
        );
    }
    if (root()) {
      separator("File operations");
      item("New File", () => beginCreate(root(), false));
      item("New Folder", () => beginCreate(root(), true));
      item("Paste", () => paste(null), { shortcut: IS_MAC ? "⌘V" : "Ctrl+V" });
      separator("Copy paths");
      item("Copy Path", () => clipboard(root()));
      item("Refresh", refresh);
    }
    return actions;
  }

  function onContextMenu(event: MouseEvent) {
    const path =
      event.target instanceof Element
        ? event.target.closest<HTMLElement>("[data-fs-path]")?.dataset.fsPath
        : undefined;
    openContext(event, path ? { path, directory: isDirectory(path) } : null);
  }

  function keyDown(event: KeyboardEvent) {
    if (
      !enabled() ||
      event.defaultPrevented ||
      event.isComposing ||
      edit() ||
      contextOpen() ||
      (event.target instanceof Element &&
        event.target.closest("input, textarea, [contenteditable=true]"))
    )
      return;
    const path = anchor();
    const key = event.key.toLowerCase();
    const model = tree();
    const index = path ? (model.entryIndices.get(path) ?? -1) : -1;
    const row = model.entries[index];
    if (
      isPrimaryModifierPressed(event) &&
      !(event.ctrlKey && event.metaKey) &&
      !event.altKey &&
      !event.shiftKey
    ) {
      if (key === "v") {
        event.preventDefault();
        paste(path ? destinationDir(path) : null);
      } else if (key === "c" && selected().size) {
        event.preventDefault();
        copyFiles([...selected()]);
      }
      return;
    }
    switch (event.key) {
      case "ContextMenu":
      case "F10":
        if (event.key === "F10" && !event.shiftKey) return;
        openContext(
          event,
          row ? { path: row.path, directory: isDirectory(row.path) } : null,
        );
        return;
      case "ArrowDown":
      case "ArrowUp":
      case "Home":
      case "End": {
        const count = model.entries.length;
        if (!count) return;
        const delta = event.key === "ArrowDown" ? 1 : -1;
        const next =
          event.key === "Home"
            ? 0
            : event.key === "End" || (index === -1 && delta === -1)
              ? count - 1
              : Math.max(0, Math.min(count - 1, index + delta));
        select(model.entries[next].path, true);
        break;
      }
      case "ArrowRight":
        if (!row || !isDirectory(row.path)) return;
        if (!expanded().has(row.path)) expand(row.path, true);
        else if (model.entries[index + 1]?.parent === row.path)
          select(model.entries[index + 1].path, true);
        break;
      case "ArrowLeft":
        if (!row) return;
        if (isDirectory(row.path) && expanded().has(row.path))
          expand(row.path, false);
        else if (row.parent !== root()) select(row.parent, true);
        break;
      case "Enter":
        if (!row) return;
        if (isDirectory(row.path)) expand(row.path, !expanded().has(row.path));
        else props.onOpenFile(row.path);
        break;
      case "F2":
        if (!row || selected().size > 1) return;
        setEdit({ path: row.path, kind: "rename" });
        scrollTo(row.path);
        break;
      case "Escape":
        if (!row || selected().size < 2) return;
        select(row.path);
        break;
      default:
        return;
    }
    event.preventDefault();
  }
  return {
    get uploadInput() { return uploadInput; },
    set uploadInput(value: typeof uploadInput) { uploadInput = value; },
    get folderInput() { return folderInput; },
    set folderInput(value: typeof folderInput) { folderInput = value; },
    openContext,
    keyDown,
    onContextMenu,
    menuActions,
  };
}
