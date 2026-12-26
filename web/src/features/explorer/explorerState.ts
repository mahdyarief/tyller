import { commands } from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { parentDir } from "@/core/pathParent";
import { IS_WINDOWS, isPrimaryModifierPressed } from "@/core/platform";
import { focusedFolder, setExplorerFolder } from "@/features/explorer/lib/explorerFolder";
import { places } from "@/features/explorer/lib/places";
import { toast } from "@/ui/toast";
import type { VirtualListHandle } from "@/ui/virtual-list/virtual-list";
import { createEffect, createMemo, createSignal, createUniqueId, untrack } from "solid-js";
import { useStateStreamToken } from "@/core/state";
import { type Edit, equalTreeRows, isLoading, rootName, rowKey, type TreeRows, treeRows } from "./tree";
import { useExplorer } from "./useExplorer";
import type { ExplorerProps } from "./ExplorerTree";
import { envKey } from "./explorerScope";
import type { Context } from "./explorerScope";

export function createExplorerState(props: ExplorerProps) {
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
  return {
    explorer,
    setSelectWhenListed,
    keyPath,
    liveId,
    get pasteBusy() { return pasteBusy; },
    set pasteBusy(value: typeof pasteBusy) { pasteBusy = value; },
    reportError,
    isDirectory,
    perform,
    get cancelConflict() { return cancelConflict; },
    set cancelConflict(value: typeof cancelConflict) { cancelConflict = value; },
    get moving() { return moving; },
    set moving(value: typeof moving) { moving = value; },
    workspace,
    enabled,
    query,
    edit,
    get viewport() { return viewport; },
    set viewport(value: typeof viewport) { viewport = value; },
    windows,
    root,
    selected,
    select,
    names,
    expanded,
    expand,
    get revealExpansion() { return revealExpansion; },
    set revealExpansion(value: typeof revealExpansion) { revealExpansion = value; },
    setContextOpen,
    setEdit,
    shownMeta,
    node,
    token,
    get lastTree() { return lastTree; },
    set lastTree(value: typeof lastTree) { lastTree = value; },
    tree,
    setSelected,
    anchor,
    setAnchor,
    get lastActivePath() { return lastActivePath; },
    set lastActivePath(value: typeof lastActivePath) { lastActivePath = value; },
    get announced() { return announced; },
    set announced(value: typeof announced) { announced = value; },
    get settled() { return settled; },
    set settled(value: typeof settled) { settled = value; },
    get place() { return place; },
    set place(value: typeof place) { place = value; },
    get topRow() { return topRow; },
    set topRow(value: typeof topRow) { topRow = value; },
    get list() { return list; },
    set list(value: typeof list) { list = value; },
    placeKey,
    get focusFrame() { return focusFrame; },
    set focusFrame(value: typeof focusFrame) { focusFrame = value; },
    search,
    get container() { return container; },
    set container(value: typeof container) { container = value; },
    focusTree,
    selectWhenListed,
    scrollTo,
    reveal,
    setReveal,
    held,
    closeSearch,
    setSearch,
    spaceId,
    get frame() { return frame; },
    set frame(value: typeof frame) { frame = value; },
    rowId,
    setConfirmDelete,
    setContext,
    remote,
    confirmDelete,
    beginCreate,
    refresh,
    contextOpen,
    destinationDir,
    selectWithModifiers,
    finishEdit,
    get searchCarried() { return searchCarried; },
    set searchCarried(value: typeof searchCarried) { searchCarried = value; },
    setQuery,
    editKey,
    context,
  };
}
