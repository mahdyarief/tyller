import {
  type CopyResult,
  commands,
  type Preferences,
  type SearchHit,
  type WorkspaceEnv,
} from "@/core/commands";
import { hostRevealPath, revealLabel } from "@/core/desktopPaths";
import { errorMessage } from "@/core/errorMessage";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { parentDir, relativePathForCopy } from "@/core/pathParent";
import { writeClipboardText } from "@/core/textClipboard";
import { IS_MAC, IS_WINDOWS, isPrimaryModifierPressed } from "@/core/platform";
import { excludeNestedSources } from "@/features/explorer/lib/batchMove";
import { isWithinRoot } from "@/features/explorer/lib/cwdFollow";
import { focusedFolder, setExplorerFolder } from "@/features/explorer/lib/explorerFolder";
import { places, rememberPlace } from "@/features/explorer/lib/places";
import { downloadMenuItem, isZipPath, showsUploadItems, uploadTargetDir } from "@/features/explorer/lib/transferMenu";
import { isLiveServerPage } from "@/features/live-server/liveServer";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/ui/button";
import { FileIcon, FolderIcon } from "@/ui/FileIcon";
import { Icon } from "@/ui/Icon";
import { type MenuAction, MenuActions } from "@/ui/menu-items";
import { type MenuAnchor, MenuPopup } from "@/ui/menu-popup";
import { type ToastId, toast } from "@/ui/toast";
import {
  VirtualList,
  type VirtualListHandle,
} from "@/ui/virtual-list/VirtualList";
import {
  ArrowRight01Icon,
  ArrowUp01Icon,
  FileAddIcon,
  Folder01Icon,
  FolderAddIcon,
  Refresh01Icon,
  Search01Icon,
} from "@hugeicons/core-free-icons";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import { useStateStreamToken } from "@/core/state";
import { createExplorerDrag, type ExplorerPathDropTarget } from "./drag";
import { ExplorerSearch } from "./ExplorerSearch";
import { InlineName } from "./InlineName";
import { FileRowHoverCard, GIT_TEXT } from "./FileRowHoverCard";
import {
  type Edit,
  equalTreeRows,
  isLoading,
  type Row,
  rootName,
  rowKey,
  type TreeRows,
  treeRows,
} from "./tree";
import { useExplorer } from "./useExplorer";

export type FileExplorerHandle = {
  focus(): void;
  isFocused(): boolean;
  focusSearch(): void;
  reveal(path: string): void;
};

type Props = {
  rootPath: string | null;
  spaceId: string | null;
  workspace?: WorkspaceEnv | null;
  visible?: boolean;
  preferences: Preferences;
  activeFilePath?: string | null;
  onOpenFile(path: string, pin?: boolean): void;
  onOpenFileToSide?(path: string): void;
  onRevealInTerminal?(path: string): void;
  onOpenInSourceControl?(path: string): void;
  onOpenGitHistory?(path: string): void;
  onServeLive?(path: string): void;
  onPathRenamed?(
    from: string,
    to: string,
    workspace: WorkspaceEnv | null,
  ): void;
  onPathsDeleted?(paths: string[], workspace: WorkspaceEnv | null): void;
  canReplacePath?(
    path: string,
    workspace: WorkspaceEnv | null,
  ): boolean | Promise<boolean>;
  pathDropTarget?: ExplorerPathDropTarget;
  register?(handle: FileExplorerHandle | undefined): void;
  onError?(error: unknown): void;
  onPickFolder?(): void;
  /** The shown folder holds a `.git`: at the first look, or since `git init`. */
  onRepository?(): void;
  /** The Space's folder, shown when `rootPath` below it cannot be opened. */
  spaceRoot?: string | null;
  /** Row 112: I's scoped transfer bridge (browser/SSH). Unset = unavailable. */
  transfer?: {
    upload(files: File[], destDir: string): Promise<{ failed: string[] }>;
    downloadFile(path: string): Promise<void>;
    downloadZip(paths: string[]): Promise<void>;
    cancel(): void;
  } | null;
};

type Target = { path: string; directory: boolean };
type Context = {
  anchor: MenuAnchor;
  target: Target | null;
  paths: string[];
  search: boolean;
};

type Scope = {
  rootPath: string;
  spaceId: string;
  workspace: WorkspaceEnv | null;
};

const sameScope = (a: Scope, b: Scope) =>
  a.rootPath === b.rootPath && samePlace(a, b);
const samePlace = (a: Scope, b: Scope) =>
  a.spaceId === b.spaceId && envKey(a.workspace) === envKey(b.workspace);
const envKey = (env: WorkspaceEnv | null) =>
  env?.kind === "wsl"
    ? `wsl:${env.distro}`
    : env?.kind === "ssh"
      ? `ssh:${env.host}`
      : "local";

const ROW_HEIGHT = 24;
// A shorter wait shows nothing: a text that only flashes looks like a fault.
const SLOW_MS = 500;

// Rust keeps one file clipboard per webview, shared across workspace changes.
// Only pastes queued behind a failed copy should skip the old contents.
type CopyFailure = { reason: unknown; reported: boolean };
let pendingFileClipboard: Promise<CopyFailure | undefined> | undefined;

export function FileExplorer(props: Props) {
  const token = useStateStreamToken();
  // The Space's folder instead of the terminal's, until the terminal moves.
  const [atSpaceRoot, setAtSpaceRoot] = createSignal(false);
  const [ready, setReady] = createSignal<Scope>();
  const [search, setSearch] = createSignal(false);
  const [query, setQuery] = createSignal("");
  let host: HTMLDivElement | undefined;
  let focusMoves = false;
  createEffect(
    () => [props.rootPath, props.spaceId, token()] as const,
    () => {
      setAtSpaceRoot(false);
    },
  );
  const below = () => !!props.spaceRoot && props.rootPath !== props.spaceRoot;
  const scope = createMemo((): Scope | null => {
    const { spaceId, workspace } = props;
    const rootPath =
      atSpaceRoot() && props.spaceRoot ? props.spaceRoot : props.rootPath;
    if (!rootPath || !spaceId) return null;
    return { rootPath, spaceId, workspace: workspace ?? null };
  });
  // The folder on screen stays until the next one has its rows.
  const layers = createMemo((previous: Scope[] | undefined): Scope[] => {
    const wanted = scope();
    if (!wanted) return [];
    const next = previous?.find((item) => sameScope(item, wanted)) ?? wanted;
    const shown = previous?.find((item) => item === ready());
    return shown &&
      shown !== next &&
      samePlace(shown, next) &&
      props.visible !== false
      ? [shown, next]
      : [next];
  });
  return (
    <Show
      when={layers().length}
      fallback={
        <div class="flex h-full flex-col items-center justify-center gap-2 p-6 text-center">
          <Icon
            icon={Folder01Icon}
            size={24}
            strokeWidth={1.5}
            class="text-muted-foreground"
          />
          <div class="text-xs text-muted-foreground">No current directory</div>
        </div>
      }
    >
      <div
        class="relative h-full"
        ref={(element) => {
          host = element;
        }}
      >
        <For each={layers()}>
          {(scope) => (
            <div
              class={["absolute inset-0", layers()[0] !== scope && "invisible"]}
              aria-hidden={layers()[0] !== scope ? "true" : undefined}
            >
              <Explorer
                {...props}
                scope={scope}
                front={layers()[0] === scope}
                search={search()}
                setSearch={setSearch}
                query={query()}
                setQuery={setQuery}
                onReady={() => {
                  focusMoves = !!host?.contains(document.activeElement);
                  setReady(scope);
                }}
                onFail={() => {
                  if (below() && scope.rootPath !== props.spaceRoot)
                    setAtSpaceRoot(true);
                  else setReady(scope);
                }}
                takeFocus={() => {
                  const take = focusMoves;
                  focusMoves = false;
                  return take;
                }}
                spaceRootToggle={
                  below()
                    ? {
                        up: !atSpaceRoot(),
                        toggle: () => setAtSpaceRoot((value) => !value),
                      }
                    : undefined
                }
              />
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}

type ExplorerProps = Props & {
  scope: Scope;
  /** On screen; false while its rows load behind the previous folder. */
  front: boolean;
  search: boolean;
  setSearch(open: boolean): void;
  query: string;
  setQuery(query: string): void;
  onReady(): void;
  onFail(): void;
  takeFocus(): boolean;
  spaceRootToggle?: { up: boolean; toggle(): void };
};

function Explorer(props: ExplorerProps) {
  const { rootPath, spaceId, workspace } = untrack(() => props.scope);
  // Remote `/app/` pages allow browsing/expansion/refresh only; file
  // mutations and desktop actions stay native-only.
  const remote = isRemoteWorkspace();
  const windows = IS_WINDOWS && workspace?.kind !== "wsl";
  const reportError = (error: unknown) => {
    if (props.onError) props.onError(error);
    else toast.error(errorMessage(error));
  };
  const explorer = useExplorer(
    {
      rootPath,
      spaceId,
      workspace,
      get visible() {
        return props.visible;
      },
      get preferences() {
        return props.preferences;
      },
    },
    reportError,
  );
  const repository = createMemo(() => !!explorer.meta()?.repository);
  createEffect(repository, (present) => {
    if (present) props.onRepository?.();
  });
  const token = useStateStreamToken();
  const placeKey = `${spaceId}|${envKey(workspace)}|${rootPath}`;
  let place = places.get(placeKey);
  let lastTree = place?.tree;
  // Not reactive in `lastTree`: it only changes while the live tree shows.
  const heldTree = () =>
    lastTree &&
    lastTree.session === token() &&
    lastTree.meta.preferences.showHidden === props.preferences.showHidden
      ? lastTree
      : undefined;
  /** The open root, once its tree can replace the held one without a jump. */
  const liveId = createMemo((previous: string | undefined) => {
    const id = explorer.id();
    if (!id || id === previous || !heldTree()) return id;
    const meta = explorer.meta();
    return meta && !treeRows(meta, explorer.nodes(), null).rows.some(isLoading)
      ? id
      : undefined;
  });
  /** Shown until then; it can be looked at, not used. */
  const held = createMemo(() =>
    liveId() || explorer.openingError() ? undefined : heldTree(),
  );
  const shownMeta = () => held()?.meta ?? explorer.meta();
  const shownNodes = () => held()?.nodes ?? explorer.nodes();
  const root = () => shownMeta()?.root ?? rootPath;
  const enabled = () =>
    props.front && props.visible !== false && !!liveId();
  const expanded = createMemo(() => new Set(shownMeta()?.expanded));
  const [edit, setEdit] = createSignal<Edit | null>(null);
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(
    place?.selected ?? new Set(),
  );
  const [anchor, setAnchor] = createSignal<string | null>(
    place?.anchor ?? null,
  );
  const [selectWhenListed, setSelectWhenListed] = createSignal<string[]>([]);
  const search = () => props.search;
  const query = () => props.query;
  const { setSearch, setQuery } = untrack(() => props);
  // Search that was already open must not take the focus from the terminal.
  let searchCarried = untrack(search);
  const [context, setContext] = createSignal<Context>();
  const [contextOpen, setContextOpen] = createSignal(false);
  const [confirmDelete, setConfirmDelete] = createSignal(false);
  const [reveal, setReveal] = createSignal<string | null>(null);
  let viewport: HTMLElement | undefined;
  let container!: HTMLDivElement;
  let list: VirtualListHandle | undefined;
  let frame = 0;
  let focusFrame = 0;
  const rowId = (path: string) => `${treeId}-${tree().entryIndices.get(path)}`;
  const treeId = createUniqueId();
  let pasteBusy = false;
  let moving = false;
  // Back with the same file active: its selection and position are kept.
  let lastActivePath = place?.active ?? null;
  let topRow = 0;
  let settled = false;
  let announced = false;
  let revealExpansion: string | undefined;
  let cancelConflict: (() => void) | undefined;

  const tree = createMemo((previous: TreeRows | undefined) => {
    const meta = shownMeta() ?? { root: rootPath, expanded: [] };
    const next = treeRows(meta, shownNodes(), edit());
    return previous && equalTreeRows(previous, next) ? previous : next;
  });
  const editKey = () => {
    const current = edit();
    if (!current) return;
    return rowKey({
      kind: current.kind === "rename" ? "entry" : "create",
      path: current.path,
    });
  };
  const node = (path: string) => shownNodes()[path];
  const isDirectory = (path: string) =>
    path === root() || node(path)?.entry?.kind === "dir";
  const destinationDir = (path: string) =>
    isDirectory(path) ? path : parentDir(path, windows, root());
  createEffect(
    () =>
      props.front
        ? focusedFolder(root(), selected(), isDirectory)
        : undefined,
    (folder) => {
      if (folder !== undefined) setExplorerFolder(folder);
    },
  );
  const names = (path: string) =>
    node(path)?.entry?.name ?? rootName(path, windows);
  const keyPath = (path: string) =>
    windows ? path.replaceAll("\\", "/") : path;

  function focusTree() {
    viewport?.focus({ preventScroll: true });
  }

  // Row 112: HTML5 file drop (browser). Scope check: re-verify dest is inside
  // root at drop time (after async enumeration in transfer.upload).

  function closeSearch() {
    searchCarried = false;
    setSearch(false);
    setQuery("");
    if (query().trim()) {
      cancelAnimationFrame(focusFrame);
      focusFrame = requestAnimationFrame(focusTree);
    } else focusTree();
  }

  function scrollTo(path: string, create = false) {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => {
      const index = create
        ? tree().rows.findIndex(
            (row) => row.kind === "create" && row.path === path,
          )
        : tree().rowIndices.get(path);
      if (index !== undefined && index >= 0) list?.scrollToIndex(index);
    });
  }

  function select(path: string, scroll = false) {
    setSelected(new Set([path]));
    setAnchor(path);
    if (scroll) scrollTo(path);
  }

  function selectWithModifiers(path: string, event: MouseEvent) {
    const modifier = isPrimaryModifierPressed(event);
    const start = tree().entryIndices.get(anchor() ?? "");
    const end = tree().entryIndices.get(path);
    if (event.shiftKey && start !== undefined && end !== undefined) {
      setSelected(
        new Set(
          tree()
            .entries.slice(Math.min(start, end), Math.max(start, end) + 1)
            .map((row) => row.path),
        ),
      );
    } else if (modifier) {
      const next = new Set(selected());
      if (next.has(path)) next.delete(path);
      else next.add(path);
      setSelected(next);
      setAnchor(next.has(path) ? path : ([...next].at(-1) ?? null));
    } else select(path);
  }

  function perform<T>(
    run: (id: string) => Promise<T>,
    message?: string,
    id = liveId(),
  ) {
    if (!id || !explorer.isCurrent(id)) return;
    void run(id).catch((error) => {
      if (explorer.isCurrent(id))
        reportError(message ? `${message}: ${errorMessage(error)}` : error);
    });
  }

  function refresh() {
    if (explorer.openingError()) explorer.retry();
    else perform((id) => commands.explorerRefresh(id, root()));
  }

  function expand(path: string, value: boolean, rootId?: string) {
    perform(
      (id) => commands.explorerSetExpanded(id, path, value),
      undefined,
      rootId,
    );
  }

  function beginCreate(path: string, directory: boolean) {
    if (!enabled() || (path !== root() && !isDirectory(path))) return;
    setEdit({ path, kind: directory ? "dir" : "file" });
    if (path !== root() && !expanded().has(path)) expand(path, true);
    scrollTo(path, true);
  }

  function finishEdit(name?: string) {
    const editing = edit();
    setEdit(null);
    focusTree();
    if (!editing || !name) return;
    if (editing.kind === "rename") {
      perform(async (id) => {
        const to = await commands.explorerRename(id, editing.path, name);
        if (!to) return;
        if (explorer.isCurrent(id)) setSelectWhenListed([to]);
        props.onPathRenamed?.(editing.path, to, workspace);
      }, "Rename failed");
    } else {
      perform(
        (id) =>
          commands.explorerCreate(
            id,
            editing.path,
            name,
            editing.kind === "dir",
          ),
        "Create failed",
      );
    }
  }

  function chooseCopies(result: CopyResult, id: string) {
    if (!explorer.isCurrent(id)) return;
    if (result.failed.length) {
      const { source, message } = result.failed[0];
      toast.error(
        result.created.length
          ? "Some items could not be copied"
          : "Copy failed",
        {
          description: `${source}: ${message}`,
        },
      );
    }
    if (result.created.length) setSelectWhenListed(result.created.map(keyPath));
  }

  function queueFileClipboard(
    action: "copy" | "paste",
    run: (id: string) => Promise<unknown>,
  ) {
    const id = liveId();
    const pasting = action === "paste";
    if (!id || !explorer.isCurrent(id) || (pasting && pasteBusy)) return;
    if (pasting) pasteBusy = true;
    const previous = pendingFileClipboard;
    const execute = async (): Promise<CopyFailure | undefined> => {
      const failure = previous && (await previous);
      if (pasting && failure) return failure;
      if (!explorer.isCurrent(id))
        return pasting
          ? undefined
          : { reason: "Source workspace changed", reported: false };
      try {
        await run(id);
      } catch (reason) {
        if (!pasting) return { reason, reported: false };
        if (explorer.isCurrent(id))
          reportError(`Paste failed: ${errorMessage(reason)}`);
      }
    };
    const pending = execute();
    pendingFileClipboard = pending;
    void pending.then((failure) => {
      if (pendingFileClipboard === pending) pendingFileClipboard = undefined;
      if (pasting) pasteBusy = false;
      if (failure && !failure.reported && explorer.isCurrent(id)) {
        failure.reported = true;
        reportError(`Could not copy files: ${errorMessage(failure.reason)}`);
      }
    });
  }

  function copyFiles(paths: string[]) {
    queueFileClipboard("copy", (id) =>
      commands.explorerClipboardSet(id, paths),
    );
  }

  function paste(directory: string | null) {
    queueFileClipboard("paste", async (id) => {
      if (directory && !isDirectory(directory))
        throw new Error("The destination folder is no longer available");
      const result = await commands.explorerPaste(id, directory);
      if (!explorer.isCurrent(id)) return;
      if (!result.created.length && !result.failed.length)
        toast.message("No files on the clipboard");
      else chooseCopies(result, id);
    });
  }

  function copy(
    sources: string[],
    destination: string,
    renameOnConflict: boolean,
  ) {
    perform(async (id) => {
      chooseCopies(
        await commands.explorerCopy(id, sources, destination, renameOnConflict),
        id,
      );
    }, "Copy failed");
  }

  function replaceConflict(name: string) {
    return new Promise<boolean>((resolve) => {
      let toastId: ToastId;
      let settled = false;
      const finish = (replace: boolean) => {
        if (settled) return;
        settled = true;
        cancelConflict = undefined;
        toast.dismiss(toastId);
        resolve(replace);
      };
      cancelConflict = () => finish(false);
      toastId = toast.warning(`"${name}" already exists`, {
        duration: Infinity,
        action: { label: "Replace", onClick: () => finish(true) },
        cancel: { label: "Skip", onClick: () => finish(false) },
        onDismiss: () => finish(false),
      });
    });
  }

  function move(sources: string[], hovered: string | null) {
    if (moving) return;
    perform(async (id) => {
      moving = true;
      let failed = 0;
      try {
        const moves = await commands.explorerPlanMove(
          id,
          sources,
          hovered,
          true,
        );
        for (const item of moves) {
          if (!explorer.isCurrent(id)) break;
          try {
            let result = await commands.explorerMove(
              id,
              item.from,
              item.to,
              null,
            );
            if (result.status === "conflict" && result.replaceable) {
              const allowed = async () => {
                const canReplace = await props.canReplacePath?.(
                  item.to,
                  workspace,
                );
                if (canReplace === false && explorer.isCurrent(id))
                  toast.warning("Close destination before replacing");
                return canReplace !== false;
              };
              if (
                !explorer.isCurrent(id) ||
                !(await allowed()) ||
                !explorer.isCurrent(id)
              )
                continue;
              if (
                !(await replaceConflict(item.name)) ||
                !explorer.isCurrent(id)
              )
                continue;
              if (!(await allowed()) || !explorer.isCurrent(id)) continue;
              result = await commands.explorerMove(
                id,
                item.from,
                item.to,
                result.token,
              );
            }
            if (result.status === "moved")
              props.onPathRenamed?.(item.from, item.to, workspace);
            else failed++;
          } catch {
            failed++;
          }
        }
        if (failed && explorer.isCurrent(id))
          reportError("Some items could not be moved");
      } finally {
        moving = false;
      }
    }, "Move failed");
  }

  const drag = createExplorerDrag({
    enabled: () => enabled() && !query().trim() && !edit(),
    viewport: () => viewport,
    target: ({ path }) =>
      path
        ? isDirectory(path)
          ? path
          : parentDir(path, windows, root())
        : root(),
    parent: (path) => parentDir(path, windows, root()),
    selected(path) {
      if (selected().has(path))
        return excludeNestedSources([...selected()], windows);
      select(path);
      return [path];
    },
    label: names,
    onInternalDrop(sources, { hit, destination }, copyDrop) {
      if (copyDrop) copy(sources, destination, true);
      else move(sources, hit.path);
    },
    onExternalDrop: (sources, destination) => copy(sources, destination, false),
    pathDropTarget: () => props.pathDropTarget,
    onError: reportError,
  });

  createEffect(
    () => {
      const path = drag.destination();
      return enabled() && path && path !== root() && !expanded().has(path)
        ? path
        : null;
    },
    (path) => {
      if (!path) return;
      const timer = setTimeout(() => expand(path, true), 700);
      return () => clearTimeout(timer);
    },
  );

  createEffect(
    () => enabled(),
    (active) => {
      if (active) return;
      cancelConflict?.();
      revealExpansion = undefined;
      setContextOpen(false);
      setEdit(null);
    },
  );

  const loaded = () => !!shownMeta() && !!node(root())?.children;
  createEffect(
    () => {
      const session = token();
      const meta = explorer.meta();
      const nodes = explorer.nodes();
      return session && liveId() && meta && nodes[meta.root]?.children
        ? { session, meta, nodes }
        : undefined;
    },
    (tree) => {
      if (tree) lastTree = tree;
    },
  );
  const [slow, setSlow] = createSignal(false);
  createEffect(
    () => props.visible !== false && !loaded(),
    (waiting) => {
      if (!waiting) return;
      const timer = setTimeout(() => setSlow(true), SLOW_MS);
      return () => {
        clearTimeout(timer);
        setSlow(false);
      };
    },
  );
  createEffect(
    () => [tree().rowIndices, loaded(), props.activeFilePath] as const,
    ([indices, ready, active]) => {
      if (!ready) return;
      const currentSelection = untrack(selected);
      const remaining = new Set(
        [...currentSelection].filter((path) => indices.has(path)),
      );
      if (remaining.size !== currentSelection.size) setSelected(remaining);
      const selectedPath = untrack(anchor);
      if (selectedPath && !remaining.has(selectedPath)) setAnchor(null);
      const activePath = active ? keyPath(active) : null;
      if (
        activePath !== lastActivePath &&
        // The Space's tabs can arrive after its folder.
        (activePath ? indices.has(activePath) : announced)
      ) {
        lastActivePath = activePath;
        if (activePath) select(activePath, true);
      }
    },
  );
  function announce() {
    if (announced || !untrack(liveId)) return;
    announced = true;
    if (!untrack(() => props.activeFilePath)) lastActivePath = null;
    props.onReady();
  }
  createEffect(() => [loaded(), liveId()] as const, ([ready]) => {
    if (!ready) return;
    if (settled) {
      announce();
      return;
    }
    let settle = 0;
    // The list measures itself first; a few frames at most.
    const attempt = (left: number) => {
      settle = requestAnimationFrame(() => {
        if (
          left &&
          viewport?.clientHeight &&
          tree().rows.length &&
          !viewport.querySelector("[data-virtual-row-index]")
        ) {
          attempt(left - 1);
          return;
        }
        settled = true;
        if (place) {
          topRow = place.row;
          list?.scrollToIndex(Math.min(topRow, tree().rows.length - 1), {
            align: "start",
          });
        }
        place = undefined;
        announce();
      });
    };
    attempt(10);
    return () => cancelAnimationFrame(settle);
  });
  createEffect(
    () => explorer.openingError() || node(root())?.error,
    (error) => {
      if (!error) return;
      // Refused or gone: its old files must not show again.
      lastTree = undefined;
      const kept = places.get(placeKey);
      if (kept) kept.tree = undefined;
      props.onFail();
    },
  );
  createEffect(
    () => props.front,
    (front) => {
      if (!front || !props.takeFocus()) return;
      cancelAnimationFrame(focusFrame);
      focusFrame = requestAnimationFrame(() => {
        const input = search()
          ? container.querySelector<HTMLInputElement>(
              'input[aria-label="Search files"]',
            )
          : null;
        if (input) input.focus({ preventScroll: true });
        else focusTree();
      });
    },
  );
  createEffect(
    () => {
      const paths = selectWhenListed();
      return paths.length
        ? paths.filter((path) => tree().rowIndices.has(path))
        : paths;
    },
    (visible) => {
      if (!visible.length) return;
      setSelectWhenListed([]);
      setSelected(new Set(visible));
      setAnchor(visible.at(-1) ?? null);
      scrollTo(visible[0]);
    },
  );

  const revealStep = createMemo(() => {
    const path = reveal();
    const meta = explorer.meta();
    const rootId = liveId();
    if (!path || !meta || !rootId || props.visible === false) return;
    if (tree().rowIndices.has(path)) return { path, select: true } as const;
    const parents: string[] = [];
    let parent = parentDir(path, windows);
    while (parent !== meta.root && parent !== path) {
      parents.unshift(parent);
      const next = parentDir(parent, windows);
      if (next === parent) return;
      parent = next;
    }
    if (parent !== meta.root) return;
    for (const directory of parents) {
      const entry = node(directory);
      if (entry?.entry?.kind !== "dir") return;
      if (!expanded().has(directory))
        return { path: directory, select: false, rootId } as const;
    }
  });
  createEffect(revealStep, (step) => {
    if (!step) return;
    if (step.select) {
      setReveal(null);
      revealExpansion = undefined;
      select(step.path, true);
    } else if (step.path !== revealExpansion) {
      revealExpansion = step.path;
      expand(step.path, true, step.rootId);
    }
  });
  createEffect(
    () => [tree(), edit()] as const,
    ([model, editing]) => {
      if (
        editing &&
        editing.kind !== "rename" &&
        model.rows.some(
          (row) => row.kind === "create" && row.path === editing.path,
        )
      )
        scrollTo(editing.path, true);
    },
  );

  createEffect(
    // Without a handle the app keeps a wish for focus until there is one.
    () => props.front && props.visible !== false && !held(),
    (visible) => {
      if (!visible) return;
      props.register?.({
        focus() {
          focusTree();
          const first = tree().entries[0];
          if (!selected().size && first) select(first.path, true);
        },
        isFocused: () => container.contains(document.activeElement),
        focusSearch() {
          if (
            search() &&
            document.activeElement?.getAttribute("aria-label") ===
              "Search files"
          )
            closeSearch();
          else {
            setSearch(true);
            container
              .querySelector<HTMLInputElement>(
                'input[aria-label="Search files"]',
              )
              ?.focus();
          }
        },
        reveal(path) {
          closeSearch();
          revealExpansion = undefined;
          setReveal(keyPath(path));
        },
      });
      return () => props.register?.(undefined);
    },
  );
  onCleanup(() => {
    if (settled)
      rememberPlace(spaceId, placeKey, {
        row: topRow,
        active: lastActivePath,
        selected: untrack(selected),
        anchor: untrack(anchor),
        tree: lastTree,
      });
    cancelAnimationFrame(frame);
    cancelAnimationFrame(focusFrame);
    cancelConflict?.();
  });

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
        : viewport;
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

  function renderRow(row: Row) {
    const indentation = { "padding-left": `${6 + row.depth * 12}px` };
    if (row.kind === "status") {
      const error =
        row.path === root()
          ? explorer.openingError() || (row.error ? row.message : "")
          : row.error
            ? row.message
            : "";
      return (
        <div
          class={[
            row.depth ? "h-6 truncate px-2 leading-6" : "px-3 py-2",
            "text-[11px]",
            error ? "text-destructive" : "text-muted-foreground",
          ]}
          style={
            row.depth
              ? { "padding-left": `${24 + row.depth * 12}px` }
              : undefined
          }
        >
          {error ||
            (row.path !== root() || slow() || !isLoading(row)
              ? row.message
              : "")}
        </div>
      );
    }
    const name = () =>
      row.kind === "entry" ? names(row.path) : row.directory ? "" : "untitled";
    // A memo: the same answer from the next tree must not rebuild the row.
    const directory = createMemo(() =>
      row.kind === "entry" ? isDirectory(row.path) : row.directory,
    );
    const open = () => row.kind === "entry" && expanded().has(row.path);
    const editing = () =>
      row.kind === "create" ||
      (edit()?.kind === "rename" && edit()?.path === row.path);
    const chosen = () => selected().has(row.path);
    const decoration = () => {
      const value = node(row.path);
      return shownMeta()?.preferences.gitDecorations &&
        row.kind === "entry" &&
        !row.gitignored &&
        value?.gitStatus
        ? GIT_TEXT[value.gitStatus]
        : "";
    };

    const icon = () => (
      <Show
        when={directory()}
        fallback={<FileIcon name={name()} class="size-4 shrink-0" />}
      >
        <FolderIcon name={name()} expanded={open()} class="size-4 shrink-0" />
      </Show>
    );
    return (
      <Show
        when={editing()}
        fallback={(() => { const buttonContent = (
          <>
            <span class="flex size-3.5 shrink-0 items-center justify-center text-muted-foreground">
              <Show when={directory()}>
                <Icon
                  icon={ArrowRight01Icon}
                  size={12}
                  strokeWidth={2.25}
                  class={["transition-transform", open() && "rotate-90"]}
                />
              </Show>
            </span>
            {icon()}
            <span
              class={["min-w-0 flex-1 truncate", !chosen() && decoration()]}
            >
              {name()}
            </span>
          </>
        ); const renderButton = (triggerProps: any) => (
          <button
            {...triggerProps}
            type="button"
            role="treeitem"
            id={rowId(row.path)}
            aria-level={row.depth + 1}
            aria-selected={chosen() ? "true" : "false"}
            aria-expanded={
              directory() ? (open() ? "true" : "false") : undefined
            }
            tabindex={-1}
            data-fs-path={row.path}
            onClick={(event) => {
              if (held() || drag.suppressClick() || edit()) return;
              focusTree();
              selectWithModifiers(row.path, event);
              if (event.shiftKey || isPrimaryModifierPressed(event)) return;
              if (directory()) expand(row.path, !open());
              else props.onOpenFile(row.path);
            }}
            onDblClick={() => {
              if (!held() && !directory() && selected().size === 1)
                setEdit({ path: row.path, kind: "rename" });
            }}
            class={[
              "group flex h-6 w-full min-w-0 cursor-pointer items-center gap-1.5 px-1.5 text-left text-xs transition-colors hover:bg-koma-hover",
              chosen()
                ? "bg-koma-active text-foreground"
                : shownMeta()?.preferences.gitDecorations &&
                    row.kind === "entry" &&
                    row.gitignored
                  ? "text-muted-foreground/70"
                  : "text-foreground/85",
              drag.destination() === row.path &&
                "bg-primary/10 ring-1 ring-inset ring-primary/60",
            ]}
            style={indentation}
          >
            {buttonContent}
          </button>
        ); return directory() || row.kind !== "entry" ? renderButton({}) : (
          <FileRowHoverCard
            path={row.path}
            name={name()}
            gitStatusCode={node(row.path)?.gitStatus ?? null}
            gitignored={row.gitignored}
            onOpenFile={props.onOpenFile}
          >
            {renderButton}
          </FileRowHoverCard>
        ); })()}
      >
        <div
          class="flex h-6 w-full min-w-0 items-center gap-1.5 px-1.5 text-xs"
          style={indentation}
        >
          <span class="size-3.5 shrink-0" />
          {icon()}
          <InlineName
            initial={row.kind === "entry" ? name() : ""}
            placeholder={
              row.kind === "create"
                ? row.directory
                  ? "New folder"
                  : "New file"
                : undefined
            }
            onCommit={finishEdit}
            onCancel={() => finishEdit()}
          />
        </div>
      </Show>
    );
  }

  return (
    <div ref={container} class="flex h-full flex-col outline-none">
      <div class="hit-dense [--hit-height:36px] flex h-9 shrink-0 items-center gap-0.5 border-b border-koma-border bg-koma-panel px-1.5">
        <span
          class="@container flex min-w-0 flex-1 items-center text-[11px] font-medium text-koma-dim"
          title={root()}
        >
          <FolderIcon
            name={rootName(root(), windows)}
            height={15}
            width={15}
            class="mx-1.5 hidden shrink-0 @min-[90px]:block"
          />
          <span class="truncate">{rootName(root(), windows)}</span>
        </span>
        <input
          ref={(el) => { uploadInput = el; }}
          type="file"
          multiple
          class="hidden"
          tabindex={-1}
          onChange={async (event) => {
            const files = [...(event.currentTarget.files ?? [])];
            event.currentTarget.value = "";
            const dest = uploadInput?.dataset.dest;
            const transfer = props.transfer;
            if (!files.length || !dest || !transfer) return;
            if (!isWithinRoot(dest, root())) { reportError("Upload destination is outside the explorer root"); return; }
            try {
              const result = await transfer.upload(files, dest);
              if (!explorer.isCurrent(explorer.id() ?? "")) return;
              if (result.failed.length) reportError(`Upload failed for ${result.failed.length} file(s): ${result.failed.join(", ")}`);
              refresh();
            } catch (e) {
              if ((e as { name?: string })?.name === "AbortError") return;
              reportError(e);
            }
          }}
        />
        <input
          ref={(el) => {
            folderInput = el;
            el?.setAttribute("webkitdirectory", "");
          }}
          type="file"
          class="hidden"
          tabindex={-1}
          onChange={async (event) => {
            const files = [...(event.currentTarget.files ?? [])];
            event.currentTarget.value = "";
            const dest = folderInput?.dataset.dest;
            const transfer = props.transfer;
            if (!files.length || !dest || !transfer) return;
            if (!isWithinRoot(dest, root())) { reportError("Upload destination is outside the explorer root"); return; }
            try {
              const result = await transfer.upload(files, dest);
              if (!explorer.isCurrent(explorer.id() ?? "")) return;
              if (result.failed.length) reportError(`Upload failed for ${result.failed.length} file(s): ${result.failed.join(", ")}`);
              refresh();
            } catch (e) {
              if ((e as { name?: string })?.name === "AbortError") return;
              reportError(e);
            }
          }}
        />
        <Show when={props.spaceRootToggle}>
          {(toggle) => {
            const label = () =>
              toggle().up ? "Go to Space folder" : "Go to terminal folder";
            return (
              <Button
                variant="ghost"
                size="icon"
                class="size-6 text-muted-foreground hover:text-foreground"
                title={label()}
                aria-label={label()}
                onClick={() => toggle().toggle()}
              >
                <Icon
                  icon={ArrowUp01Icon}
                  size={13}
                  strokeWidth={2}
                  class={[!toggle().up && "rotate-180"]}
                />
              </Button>
            );
          }}
        </Show>
        <Show when={props.onPickFolder}>
          <Button
            variant="ghost"
            size="icon"
            class="size-6 text-muted-foreground hover:text-foreground"
            title="Open folder"
            aria-label="Open folder"
            onClick={() => props.onPickFolder?.()}
          >
            <Icon icon={Folder01Icon} size={13} strokeWidth={2} />
          </Button>
        </Show>
        <Button
          variant="ghost"
          size="icon"
          class="size-6 text-muted-foreground hover:text-foreground"
          title="Search files"
          aria-label="Search files"
          onClick={() => {
            if (search()) closeSearch();
            else setSearch(true);
          }}
        >
          <Icon icon={Search01Icon} size={13} strokeWidth={2} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          class="size-6 text-muted-foreground hover:text-foreground"
          title="New file"
          aria-label="New file"
          disabled={!enabled()}
          onClick={() => beginCreate(root(), false)}
        >
          <Icon icon={FileAddIcon} size={13} strokeWidth={2} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          class="size-6 text-muted-foreground hover:text-foreground"
          title="New folder"
          aria-label="New folder"
          disabled={!enabled()}
          onClick={() => beginCreate(root(), true)}
        >
          <Icon icon={FolderAddIcon} size={13} strokeWidth={2} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          class="size-6 text-muted-foreground hover:text-foreground"
          title="Refresh"
          aria-label="Refresh"
          onClick={refresh}
        >
          <Icon icon={Refresh01Icon} size={12} strokeWidth={2} />
        </Button>
      </div>
      <Show when={props.front && search()}>
        <ExplorerSearch
          autofocus={!searchCarried}
          root={root()}
          workspace={workspace}
          query={query()}
          setQuery={setQuery}
          enabled={enabled()}
          showHidden={props.preferences.showHidden}
          onClose={closeSearch}
          onOpenFile={(path) => props.onOpenFile(path)}
          onMenu={(event, hit: SearchHit) =>
            openContext(event, { path: hit.path, directory: hit.is_dir }, true)
          }
        />
      </Show>
      <VirtualList
        items={tree().rows}
        getKey={rowKey}
        rowHeight={ROW_HEIGHT}
        onScroll={(event) => {
          if (settled)
            topRow = Math.round(event.currentTarget.scrollTop / ROW_HEIGHT);
        }}
        overscan={8}
        keepMountedKey={editKey()}
        role="tree"
        inert={!!held()}
        tabindex={0}
        onKeyDown={keyDown}
        aria-label="Files"
        aria-multiselectable="true"
        aria-activedescendant={anchor() ? rowId(anchor() ?? "") : undefined}
        data-explorer-drop=""
        class={[
          "tyller-visible-scrollbar min-h-0 min-w-0 flex-1 overflow-x-hidden [scrollbar-gutter:stable]",
          search() && query().trim() && "hidden",
          drag.destination() === root() &&
            "rounded-sm ring-1 ring-inset ring-primary/50",
        ]}
        elementRef={(element) => {
          viewport = element;
        }}
        listRef={(handle) => {
          list = handle;
        }}
        onPointerDown={drag.pointerDown}
        onDragOver={(e) => { if (props.transfer) e.preventDefault(); }}
        onDrop={async (e) => {
          const transfer = props.transfer;
          if (!transfer) return;
          e.preventDefault();
          if (held()) return;
          const files = [...(e.dataTransfer?.files ?? [])];
          if (!files.length) return;
          // Drop onto the actual hovered directory (elementFromPoint row).
          const hitPath = document.elementFromPoint(e.clientX, e.clientY)?.closest?.("[data-fs-path]")?.getAttribute("data-fs-path") ?? null;
          const dest = hitPath ? (isDirectory(hitPath) ? hitPath : parentDir(hitPath, windows, root())) : root();
          if (!isWithinRoot(dest, root())) { reportError("Drop destination is outside the explorer root"); return; }
          try {
            const result = await transfer.upload(files, dest);
            if (!explorer.isCurrent(explorer.id() ?? "")) return;
            if (result.failed.length) reportError(`Upload failed for ${result.failed.length} file(s)`);
            refresh();
          } catch (err) {
            if ((err as { name?: string })?.name === "AbortError") return;
            reportError(err);
          }
        }}
        onContextMenu={onContextMenu}
      >
        {renderRow}
      </VirtualList>
      <MenuPopup
        anchor={contextOpen() ? context()?.anchor : undefined}
        class="[--menu-content-min-width:11rem] p-1"
        onClose={() => setContextOpen(false)}
        onExit={() => setContext(undefined)}
      >
        {() => (
          <MenuActions
            actions={() => {
              const menu = context();
              return menu ? menuActions(menu) : [];
            }}
          />
        )}
      </MenuPopup>
      <Show when={drag.label()}>
        <div
          ref={drag.ghostRef}
          class="pointer-events-none fixed top-0 left-0 z-50 flex items-center gap-1.5 rounded-sm border border-border/70 bg-card/95 px-2 py-1 text-[12px] text-foreground shadow-md"
        >
          {drag.label()}
        </div>
      </Show>
    </div>
  );
}
