import type { WorkspaceEnv } from "@/core/commands";
import { hostRevealPath, revealLabel } from "@/core/desktopPaths";
import { IS_WINDOWS } from "@/core/platform";
import { writeClipboardText } from "@/core/textClipboard";
import { useCoarsePointer } from "@/core/useNarrowViewport";
import { Button } from "@/ui/button";
import { Checkbox } from "@/ui/checkbox";
import { Icon } from "@/ui/icon";
import { type MenuAction, MenuActions } from "@/ui/menu-items";
import { type MenuAnchor, MenuPopup } from "@/ui/menu-popup";
import {
  VirtualList,
  type VirtualListHandle,
} from "@/ui/virtual-list/virtual-list";
import { RemoveSquareIcon } from "@hugeicons/core-free-icons";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { createMemo, createSignal, createUniqueId } from "solid-js";
import {
  type ChangedFile,
  ChangedFileRow,
  hasWorktreeChanges,
  stageState,
  TOUCH_CHECK,
} from "./ChangedFileRow";
import type { HunkTarget } from "./HunkDialog";

type Props = {
  repoRoot: string;
  workspace: WorkspaceEnv | null;
  files: readonly ChangedFile[];
  selected?: string;
  busy: boolean;
  truncated: boolean;
  onRefresh(): void;
  onStage(paths: string[], unstage: boolean): void;
  onDiscard(files: readonly ChangedFile[]): void;
  onOpen(file: ChangedFile, staged: boolean): void;
  onHunks(target: HunkTarget): void;
  onOpenFile?(path: string): void;
  onError(error: unknown): void;
};

type FileMenu = { path: string; anchor: MenuAnchor };

export function ChangedFiles(props: Props) {
  const coarse = useCoarsePointer();
  const [focused, setFocused] = createSignal<string>();
  const [menu, setMenu] = createSignal<FileMenu>();
  const [menuOpen, setMenuOpen] = createSignal(false);
  function openMenu(file: ChangedFile, anchor: MenuAnchor) {
    setFocused(file.path);
    setMenu({ path: file.path, anchor });
    setMenuOpen(true);
  }
  const stageAllId = createUniqueId();
  const menuId = createUniqueId();
  const dropdownPath = () =>
    menuOpen() && menu()?.anchor.x === undefined ? menu()?.path : undefined;
  const rowId = (path: string) => `${stageAllId}-${encodeURIComponent(path)}`;
  let view: HTMLDivElement | undefined;
  let list: VirtualListHandle | undefined;
  const paths = createMemo(
    () => new Map(props.files.map((file, index) => [file.path, index])),
  );
  const windows = () => IS_WINDOWS && props.workspace?.kind !== "wsl";
  const worktreeFiles = createMemo(() =>
    props.files.filter(hasWorktreeChanges),
  );
  const stageAllState = createMemo(() => {
    const staged = props.files.some((file) => file.staged);
    return staged && props.files.some(hasWorktreeChanges)
      ? "indeterminate"
      : staged;
  });

  function toggleFile(file: ChangedFile) {
    props.onStage([file.path], stageState(file) === true);
  }

  function toggleAll() {
    const unstage = stageAllState() === true;
    props.onStage(
      props.files
        .filter(unstage ? (file) => file.staged : hasWorktreeChanges)
        .map((file) => file.path),
      unstage,
    );
  }

  function activate(file: ChangedFile) {
    setFocused(file.path);
    props.onOpen(file, !hasWorktreeChanges(file));
  }

  const actions = createMemo<MenuAction[]>(() => {
    const target = menu();
    const index = target ? paths().get(target.path) : undefined;
    if (index === undefined) return [];
    const file = props.files[index];
    const available = hasWorktreeChanges(file);
    const relative = windows() ? file.path.replaceAll("\\", "/") : file.path;
    const root = windows()
      ? props.repoRoot.replaceAll("\\", "/")
      : props.repoRoot;
    const absolute = `${root.replace(/\/$/, "")}/${relative}`;
    const reveal = hostRevealPath(absolute, props.workspace);
    const exists =
      file.worktreeStatus !== "D" && !(file.indexStatus === "D" && !available);
    const items: MenuAction[] = [
      { label: "Open Diff", select: () => activate(file) },
    ];
    if (file.staged && available)
      items.push({
        label: "Open Staged Diff",
        select: () => props.onOpen(file, true),
      });
    if (props.onOpenFile && exists)
      items.push({
        label: "Open File",
        select: () => props.onOpenFile?.(absolute),
      });
    items.push({ label: "Change actions", kind: "separator" });
    if (available)
      items.push({
        label: "Stage",
        disabled: props.busy,
        select: () => props.onStage([file.path], false),
      });
    if (file.staged)
      items.push({
        label: "Unstage",
        disabled: props.busy,
        select: () => props.onStage([file.path], true),
      });
    if (available)
      items.push({
        label: "Discard Changes",
        destructive: true,
        disabled: props.busy,
        select: () => props.onDiscard([file]),
      });
    if ((available && !file.untracked) || file.staged)
      items.push({ label: "Hunk actions", kind: "separator" });
    if (available && !file.untracked)
      items.push({
        label: "Manage Unstaged Hunks…",
        disabled: props.busy,
        select: () => props.onHunks({ file, staged: false }),
      });
    if (file.staged)
      items.push({
        label: "Manage Staged Hunks…",
        disabled: props.busy,
        select: () => props.onHunks({ file, staged: true }),
      });
    items.push(
      { label: "Copy paths", kind: "separator" },
      {
        label: "Copy Relative Path",
        select: () => void writeClipboardText(relative).catch(props.onError),
      },
      {
        label: "Copy Absolute Path",
        select: () => void writeClipboardText(absolute).catch(props.onError),
      },
    );
    if (exists && reveal)
      items.push(
        { label: "Reveal path", kind: "separator" },
        {
          label: revealLabel,
          select: () => void revealItemInDir(reveal).catch(props.onError),
        },
      );
    return items;
  });

  return (
    <VirtualList
      class="min-h-0 flex-1 overflow-x-hidden px-2 pb-2 outline-none [scrollbar-gutter:stable] focus-visible:ring-1 focus-visible:ring-primary/30"
      role="listbox"
      aria-label="Changed files"
      aria-activedescendant={
        paths().has(focused() ?? "") ? rowId(focused() ?? "") : undefined
      }
      tabindex={0}
      elementRef={(element) => {
        view = element;
      }}
      listRef={(handle) => {
        list = handle;
      }}
      items={props.files}
      getKey={(file) => file.path}
      rowHeight={coarse() ? 44 : 30}
      onKeyDown={(event) => {
        if (event.target !== view || !props.files.length) return;
        const meta = event.metaKey || event.ctrlKey;
        if (meta && event.key.toLowerCase() === "r") {
          event.preventDefault();
          props.onRefresh();
          return;
        }
        if (meta || event.altKey) return;
        const current = paths().get(focused() ?? "") ?? -1;
        let index = current;
        switch (event.key) {
          case "ArrowDown":
            index = Math.min(props.files.length - 1, current + 1);
            break;
          case "ArrowUp":
            index =
              current < 0 ? props.files.length - 1 : Math.max(0, current - 1);
            break;
          case "Home":
            index = 0;
            break;
          case "End":
            index = props.files.length - 1;
            break;
          case "Enter":
            if (current >= 0) activate(props.files[current]);
            break;
          case "s":
          case "S":
          case " ":
            if (current >= 0 && !props.busy) toggleFile(props.files[current]);
            break;
          case "d":
          case "D":
          case "Delete":
          case "Backspace":
            if (
              current >= 0 &&
              !props.busy &&
              hasWorktreeChanges(props.files[current])
            )
              props.onDiscard([props.files[current]]);
            break;
          case "ContextMenu":
          case "F10": {
            if (event.key === "F10" && !event.shiftKey) return;
            if (current >= 0) {
              const row = view?.querySelector(
                `[data-virtual-row-index="${current}"]`,
              );
              const rect =
                row?.getBoundingClientRect() ?? view?.getBoundingClientRect();
              if (rect)
                openMenu(props.files[current], {
                  trigger: view,
                  x: rect.left + 8,
                  y: rect.bottom,
                  initialFocus: "first",
                });
            }
            break;
          }
          default:
            return;
        }
        event.preventDefault();
        if (index !== current) {
          setFocused(props.files[index].path);
          list?.scrollToIndex(index);
        }
      }}
      before={
        <div class="group hit-dense [--hit-height:100%] flex h-7 items-center gap-2 px-1 pointer-coarse:h-11">
          <span class="text-[10.5px] font-semibold uppercase tracking-[0.16em] text-muted-foreground">
            Changes
          </span>
          <span class="inline-flex h-4 min-w-4 items-center justify-center rounded-full border border-border/60 px-1 text-[9.5px] font-semibold tabular-nums text-muted-foreground">
            {props.files.length}
          </span>
          <Button
            type="button"
            size="icon-xs"
            variant="ghost"
            class="opacity-0 group-hover:opacity-100 focus-visible:opacity-100 pointer-coarse:size-11 pointer-coarse:opacity-100"
            aria-label="Discard all unstaged changes"
            title="Discard all unstaged changes"
            disabled={props.busy || props.truncated || !worktreeFiles().length}
            onClick={() => props.onDiscard(worktreeFiles())}
          >
            <Icon icon={RemoveSquareIcon} size={11} />
          </Button>
          <label
            for={stageAllId}
            class="ml-auto mr-1 flex shrink-0 cursor-pointer items-center gap-1.5 text-[10.5px] font-medium text-muted-foreground"
          >
            All
            <Checkbox
              id={stageAllId}
              aria-label="Stage all changes"
              class={`size-3.5 ${TOUCH_CHECK}`}
              checked={stageAllState()}
              disabled={props.busy || props.truncated}
              onCheckedChange={toggleAll}
            />
          </label>
          <MenuPopup
            id={menuId}
            anchor={menuOpen() ? menu()?.anchor : undefined}
            class="[--menu-content-min-width:11rem] p-1"
            onClose={() => setMenuOpen(false)}
            onExit={() => setMenu(undefined)}
          >
            {() => (
              <MenuActions
                actions={actions}
                itemClass="pointer-coarse:min-h-11"
              />
            )}
          </MenuPopup>
        </div>
      }
    >
      {(file) => (
        <ChangedFileRow
          id={rowId(file.path)}
          file={file}
          openMenuId={dropdownPath() === file.path ? menuId : undefined}
          windows={windows()}
          focused={focused() === file.path}
          selected={props.selected === file.path}
          busy={props.busy}
          coarse={coarse()}
          onOpen={() => activate(file)}
          onStage={() => toggleFile(file)}
          onDiscard={() => props.onDiscard([file])}
          onMenu={(anchor) => openMenu(file, anchor)}
        />
      )}
    </VirtualList>
  );
}
