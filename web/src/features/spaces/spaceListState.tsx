import type { TabEdge } from "@/core/commands";
import { reportError } from "@/app/close";
import { commands } from "@/core/commands";
import { pathBasename } from "@/core/pathParent";
import { errorMessage } from "@/core/errorMessage";
import { IS_WINDOWS } from "@/core/platform";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { workspaceAction } from "@/features/tabs";
import { pickRemoteFolder } from "@/features/web-remote/folderPickerStore";
import { workspacePickFolder } from "@/features/web-remote/nativeAdmin";
import { toast } from "@/ui/toast";
import { createMemo, createSignal } from "solid-js";
import type { SpaceSwitcherProps } from "./SpaceSwitcher";
import { filterSpaces } from "./spaceSearch";
import { folderSpaceName } from "./lib/folderSpaceName";

export type Source =
  | { kind: "space"; id: string }
  | { kind: "tab"; id: number; spaceId: string };

export type Target =
  | { kind: "space"; id: string; edge: TabEdge }
  | { kind: "tab"; id: number; edge: TabEdge }
  | { kind: "into"; id: string };

export function draggingLabel(source: Source | undefined, state: SpaceSwitcherProps) {
  if (!source) return;
  if (source.kind === "space")
    return state.spaces.find((space) => space.id === source.id)?.name;
  const node = document.querySelector<HTMLElement>(
    `[data-drop="tab"][data-tab-id="${source.id}"] [data-tab-label]`,
  );
  return node?.textContent;
}

export function edgeFor(
  target: Target | undefined,
  kind: "tab" | "space",
  id: number | string,
) {
  return target?.kind === kind && target.id === id ? target.edge : undefined;
}

export type SpaceListProps = {
  id: string;
  trigger: HTMLButtonElement;
  state: SpaceSwitcherProps;
  askMove(id: string): void;
  expanded: () => ReadonlySet<string>;
  toggle(id: string): void;
};

export function createSpaceList(props: SpaceListProps) {
  const state = props.state;
  const remote = isRemoteWorkspace();
  const [search, setSearch] = createSignal("");
  const visibleSpaces = createMemo(() => {
    const wl = state.windowLabel ?? "main";
    const base = wl.startsWith("space-")
      ? state.spaces.filter((s) => s.id === wl.slice(6))
      : state.spaces;
    return filterSpaces(base, search());
  });
  const [editing, setEditing] = createSignal<string>();
  const [dragging, setDragging] = createSignal<Source>();
  const [drop, setDrop] = createSignal<Target>();
  const [overlay, setOverlay] = createSignal<{ x: number; y: number }>();
  let panel!: HTMLDivElement;
  let drag:
    | {
        source: Source;
        pointer: number;
        x: number;
        y: number;
        active: boolean;
        target?: Target;
      }
    | undefined;

  function close() {
    state.onOpenChange(false);
  }

  function addSpace(root: string, name = folderSpaceName(root, state.spaces)) {
    const action = workspaceAction({
      kind: "createSpace",
      name,
      root,
      env: { kind: "local" },
    }) as Promise<unknown>;
    if (remote)
      void action
        .then((result) => {
          const id = (result as { spaceId?: string } | null)?.spaceId;
          if (!id) toast.error("Could not create space");
        })
        .catch((error) => toast.error(errorMessage(error)));
  }
  function createSpace() {
    const space = state.spaces.find((entry) => entry.id === state.activeId);
    if (!space) return;
    const active = state.activeView?.tabs.find(
      (tab) => tab.id === state.activeView?.activeTabId,
    );
    const root =
      (active?.kind === "terminal" ? active.cwd : null) ??
      state.root ??
      space.root;
    if (remote) {
      if (!root) {
        toast.error("Could not create space");
        return;
      }
      addSpace(root, `Space ${state.spaces.length + 1}`);
      return;
    }
    void workspaceAction({
      kind: "createSpace",
      name: `Space ${state.spaces.length + 1}`,
      root,
      env: space.env,
    }).catch((error) => toast.error(errorMessage(error)));
  }
  function openFolder() {
    if (remote) {
      const id = state.activeId;
      if (!id) return;
      const start = state.spaces.find((s) => s.id === id)?.root ?? state.root;
      if (!start) return;
      close();
      void pickRemoteFolder(id, start)
        .then((picked) => {
          if (picked) addSpace(picked);
        })
        .catch(() => {});
      return;
    }
    // Close the spaces popover before the native folder picker opens so it
    // cannot stay in front of the picker on narrow screens.
    close();
    void workspacePickFolder(state.root ?? null)
      .then((picked) => {
        if (picked) addSpace(picked);
      })
      .catch(() => {});
  }
  function changeFolder(id: string) {
    const space = state.spaces.find((entry) => entry.id === id);
    const start = space?.root ?? state.root;
    if (!start) return;
    close();
    const pick = remote
      ? pickRemoteFolder(id, start)
      : workspacePickFolder(start);
    void pick
      .then(async (picked) => {
        if (!picked) return;
        if (!remote) {
          try {
            await commands.workspaceAuthorize(picked, null);
          } catch (error) {
            throw error;
          }
        }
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
      })
      .catch((error) => toast.error(errorMessage(error)));
  }
  function setActive(id: string) {
    const space = state.spaces.find((s) => s.id === id);
    if ((space?.view ?? "main") !== windowLabel()) {
      props.askMove(id);
      close();
      return;
    }
    void workspaceAction({ kind: "switchSpace", spaceId: id });
    close();
  }
  function jumpTo(spaceId: string, tabId: number) {
    // The host focuses only tabs of the Space this page shows.
    if (remote && spaceId !== state.activeId)
      void commands
        .workspaceCommand({ kind: "switchSpace", spaceId })
        .then(() => commands.workspaceCommand({ kind: "focusTab", tabId }))
        .catch(reportError);
    else void workspaceAction({ kind: "focusTab", tabId });
    close();
  }

  const windowLabel = () => state.windowLabel ?? "main";

  function start(event: PointerEvent, source: Source) {
    if (event.button !== 0 || drag) return;
    drag = {
      source,
      pointer: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      active: false,
    };
    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
  }
  function findDrop(event: PointerEvent, source: Source): Target | undefined {
    const hovered = document.elementFromPoint(event.clientX, event.clientY);
    const node =
      source.kind === "space"
        ? hovered?.closest<HTMLElement>('[data-drop="space"]')
        : hovered?.closest<HTMLElement>("[data-drop]");
    if (!node || !panel.contains(node)) return;
    const rect = node.getBoundingClientRect();
    const edge =
      event.clientY < rect.top + rect.height / 2 ? "before" : "after";
    const space = node.dataset.spaceId;
    if (source.kind === "space")
      return space && source.id !== space
        ? { kind: "space", id: space, edge }
        : undefined;
    if (space)
      return source.spaceId !== space ? { kind: "into", id: space } : undefined;
    const tab = Number(node.dataset.tabId);
    if (Number.isSafeInteger(tab) && tab !== source.id)
      return { kind: "tab", id: tab, edge };
  }
  function move(event: PointerEvent) {
    if (!drag || event.pointerId !== drag.pointer) return;
    if (
      !drag.active &&
      Math.hypot(event.clientX - drag.x, event.clientY - drag.y) < 5
    )
      return;
    if (!drag.active) {
      drag.active = true;
      setDragging(drag.source);
    }
    drag.target = findDrop(event, drag.source);
    setDrop(drag.target);
    setOverlay({ x: event.clientX + 12, y: event.clientY + 8 });
  }
  function finish(event: PointerEvent, activate?: () => void) {
    if (!drag || event.pointerId !== drag.pointer) return;
    const { source, target, active } = drag;
    drag = undefined;
    setDragging(undefined);
    setDrop(undefined);
    setOverlay(undefined);
    if (event.type !== "pointerup") return;
    if (!active) {
      activate?.();
      return;
    }
    if (source.kind === "space" && target?.kind === "space") {
      const result = state.spaces
        .map((space) => space.id)
        .filter((id) => id !== source.id);
      const index = result.indexOf(target.id);
      if (index < 0 || !state.spaces.some((space) => space.id === source.id))
        return;
      result.splice(index + (target.edge === "after" ? 1 : 0), 0, source.id);
      if (result.some((id, index) => id !== state.spaces[index]?.id))
        // Remote lists only granted spaces, which is exactly what the server
        // requires: orderedIds == granted space ids.
        void workspaceAction({ kind: "reorderSpaces", orderedIds: result });
    } else if (source.kind === "tab" && target?.kind === "tab") {
      void workspaceAction({
        kind: "placeTab",
        tabId: source.id,
        targetTabId: target.id,
        edge: target.edge,
      });
    } else if (source.kind === "tab" && target?.kind === "into") {
      void workspaceAction({
        kind: "moveTab",
        tabId: source.id,
        targetSpaceId: target.id,
      });
    }
  }
  return {
    close,
    get panel() { return panel; },
    set panel(value: typeof panel) { panel = value; },
    state,
    search,
    setSearch,
    visibleSpaces,
    windowLabel,
    dragging,
    editing,
    drop,
    start,
    move,
    finish,
    setActive,
    setEditing,
    changeFolder,
    remote,
    jumpTo,
    createSpace,
    openFolder,
    overlay,
  };
}
