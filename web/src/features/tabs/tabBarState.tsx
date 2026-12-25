import type {
  CloseTarget,
  OpenTab_Deserialize,
  ShortcutId,
  SpaceMeta_Serialize,
  Tab_Serialize,
  TabGroup_Serialize as TabGroup,
  WorkspaceEnv,
} from "@/core/commands";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { type TabPointerGesture } from "@/features/tabs/tabPointerGesture";
import { type MenuAction } from "@/ui/menu-items";
import { type MenuAnchor } from "@/ui/menu-popup";
import { createEffect, createMemo, createSignal, createUniqueId, onCleanup, onSettled } from "solid-js";
import { createMainTabNames, mainTabs } from "./groupStrip";
import { type TabAgents, tabLabel } from "./tabPresentation";
import { tabWheelPixels } from "./tabWheel";
import { workspaceAction } from "./workspaceAction";

export type Popup = {
  anchor: MenuAnchor;
  class: string;
  itemClass?: string;
  actions: () => readonly MenuAction[];
};

export type TabBarProps = {
  /** The sub tabs of the card; with `groups`, every tab of the Space. */
  tabs: readonly Tab_Serialize[];
  /** `groupStrip(view)`: draws main tabs. */
  groups?: readonly TabGroup[];
  /** The + of the top strip: a new main tab. */
  onNewGroup?: () => void;
  /** The tab in front. The top strip finds its main tab by itself. */
  activeId: number | null;
  spaceId: string | null;
  spaces: readonly SpaceMeta_Serialize[];
  agents?: TabAgents;
  compact?: boolean;
  onClose: (target: CloseTarget) => void;
  /** Remote mode: create a terminal through POST /api/tabs. */
  onNewTab?: (mode: "terminal" | "blocks" | "private") => void;
  onFocusTab?: (tabId: number) => void;
  /** For the row of a card: what reaches outside it. */
  cards?: {
    many: boolean;
    /** Tabs of the whole Space: the last one stays. */
    total: number;
    canSplit: boolean;
    split(tabId: number, edge: "right" | "down"): void;
    /** Makes this the card in use: a new tab joins that one. */
    use(): Promise<void>;
    toNextCard(tabId: number): void;
    /** Joins the card of the tab with its neighbour. Only on a phone, which has no
     * button for it, and with two or more cards. */
    join?(tabId: number): void;
    place(tabId: number, targetId: number, edge: "before" | "after"): void;
    /** A dragged tab outside this strip; false when it is over it. */
    dragOver(tabId: number, point?: { x: number; y: number }): boolean;
    dropAt(tabId: number, point: { x: number; y: number }): boolean;
  };
  onSelectTab?: (tabId: number) => void;
  terminalCwd?: string | null;
  /**
   * Installed shells for the Terminal submenu (shell menu, row 73). Items
   * stay disabled until integration wires `onPickShell` through the
   * workspace open-tab command, which has no shell field yet.
   */
  shells?: readonly {
    readonly name: string;
    readonly path: string;
    readonly integrated: boolean;
  }[];
  onPickShell?: (path: string) => void;
  onNewEditor?: () => void;
  onNewGitGraph?: () => void;
  terminalShell?: string;
  spaceEnv?: WorkspaceEnv;
  onLaunchAgents?: (back: () => void, anchor: HTMLButtonElement) => void;
  onOpenNewTabMenu?: () => void;
  shortcut?: (id: ShortcutId) => string;
};

export function createTabBarState(props: TabBarProps, endDrag: (pointerId: number) => void) {
  const remote = isRemoteWorkspace();
  const menuId = createUniqueId();
  const mains = createMemo(
    () => props.groups && mainTabs(props.groups, props.tabs),
  );
  const names = createMainTabNames(
    mains,
    () => props.spaces.find(({ id }) => id === props.spaceId)?.env,
  );
  const tabs = createMemo(
    () => mains()?.map((main) => main.tabs[0]) ?? props.tabs,
  );
  const mainOf = (id: number) => mains()?.find((main) => main.id === id);
  const activeId = createMemo(() =>
    props.groups
      ? (mains()?.find((main) =>
          main.tabs.some((tab) => tab.id === props.activeId),
        )?.id ?? null)
      : props.activeId,
  );
  const labelOf = (tab: Tab_Serialize) => names().get(tab.id) ?? tabLabel(tab);
  const addLabel = () => (props.groups ? "New main tab" : "New tab");
  let newTabButton!: HTMLButtonElement;
  let scroll!: HTMLDivElement;
  let list!: HTMLDivElement;
  let drag: (TabPointerGesture & { target: HTMLElement }) | null = null;
  let previousUserSelect: string | undefined;
  let observed: HTMLElement | undefined;
  const [drop, setDrop] = createSignal<{ id: number; gap: number }>();
  const [allLanguages, setAllLanguages] = createSignal(false);
  const [editing, setEditing] = createSignal<number>();
  const [popup, setPopup] = createSignal<Popup>();
  const [menuOpen, setMenuOpen] = createSignal(false);
  const menuTrigger = () => (menuOpen() ? popup()?.anchor.trigger : undefined);
  const newTabMenuOpen = () => menuOpen() && menuTrigger() === newTabButton;
  const [pill, setPill] = createSignal<{ left: number; width: number }>();
  const [pillReady, setPillReady] = createSignal(false);
  const [entered, setEntered] = createSignal<ReadonlySet<number>>();
  let initialTabsPlaced = false;
  let resize: ResizeObserver | undefined;
  let frame = 0;

  let activeInView = false;
  function noteInView() {
    const active = observed;
    activeInView =
      !!active &&
      active.offsetLeft >= scroll.scrollLeft - 1 &&
      active.offsetLeft + active.offsetWidth <=
        scroll.scrollLeft + scroll.clientWidth + 1;
  }

  function measure() {
    const active = list.querySelector<HTMLElement>('[data-tab-active="true"]');
    if (observed !== active) {
      if (observed) resize?.unobserve(observed);
      if (active) resize?.observe(active);
      observed = active ?? undefined;
    }
    setPill(
      active
        ? { left: active.offsetLeft, width: active.offsetWidth }
        : undefined,
    );
    if (active && !frame)
      frame = requestAnimationFrame(() => setPillReady(true));
  }

  createEffect(
    () => ({ active: activeId(), ids: tabs().map((tab) => tab.id) }),
    ({ ids }) => {
      measure();
      if (!initialTabsPlaced && ids.length > 0) {
        initialTabsPlaced = true;
        setEntered(new Set(ids));
      }
    },
  );
  createEffect(
    activeId,
    (id) => {
      scroll
        .querySelector<HTMLElement>(`[data-tab-id="${id}"]`)
        ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
      noteInView();
    },
  );
  onSettled(() => {
    const wheel = (event: WheelEvent) => {
      const width = scroll.clientWidth;
      const pixels = tabWheelPixels(event, width);
      if (event.defaultPrevented || pixels === 0 || scroll.scrollWidth <= width)
        return;
      event.preventDefault();
      scroll.scrollLeft += pixels;
    };
    scroll.addEventListener("wheel", wheel, { passive: false });
    scroll.addEventListener("scroll", noteInView, { passive: true });
    let width = scroll.clientWidth;
    // The search or a badge beside the tabs takes room: an active tab in view stays
    // in view. On a phone the tabs get narrower with the strip, so where the tab is
    // now does not tell whether it was in view.
    const keepActive = () => {
      if (width !== scroll.clientWidth && activeInView)
        observed?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
      width = scroll.clientWidth;
      noteInView();
    };
    if (typeof ResizeObserver !== "undefined") {
      resize = new ResizeObserver(() => {
        measure();
        keepActive();
      });
      resize.observe(list);
      resize.observe(scroll);
      if (observed) resize.observe(observed);
    }
    return () => {
      scroll.removeEventListener("wheel", wheel);
      scroll.removeEventListener("scroll", noteInView);
      resize?.disconnect();
      cancelAnimationFrame(frame);
    };
  });
  createEffect(
    () => ({ tabs: tabs(), editingId: editing() }),
    ({ tabs, editingId }) => {
      const current = drag;
      if (
        current &&
        (editingId === current.fromId ||
          !tabs.some((tab) => tab.id === current.fromId))
      )
        endDrag(current.pointerId);
    },
  );
  onCleanup(() => {
    if (drag) endDrag(drag.pointerId);
  });

  function activate(id: number) {
    const tabId = mainOf(id)?.activeTabId ?? id;
    if (props.onSelectTab) {
      props.onSelectTab(tabId);
      return;
    }
    if (props.activeId === tabId) return;
    if (remote && props.onFocusTab) {
      props.onFocusTab(tabId);
      return;
    }
    void workspaceAction({ kind: "focusTab", tabId });
  }
  function closeTab(tabId: number) {
    props.onClose({ kind: "tab", tabId });
  }
  function openTab(tab: OpenTab_Deserialize) {
    if (props.spaceId === null) return;
    // /app/ starts terminals through the tab feed; other kinds go through
    // the scoped workspace_command like on the desktop.
    if (remote && tab.kind === "terminal") {
      props.onNewTab?.(
        tab.private ? "private" : tab.blocks ? "blocks" : "terminal",
      );
      return;
    }
    if (tab.kind === "terminal") tab.cwd = props.terminalCwd ?? null;
    void workspaceAction({
      kind: "openTab",
      spaceId: props.spaceId,
      activate: true,
      tab,
    });
  }
  return {
    get drag() { return drag; },
    set drag(value: typeof drag) { drag = value; },
    get list() { return list; },
    set list(value: typeof list) { list = value; },
    get previousUserSelect() { return previousUserSelect; },
    set previousUserSelect(value: typeof previousUserSelect) { previousUserSelect = value; },
    setDrop,
    get scroll() { return scroll; },
    set scroll(value: typeof scroll) { scroll = value; },
    activate,
    tabs,
    setPopup,
    setMenuOpen,
    setAllLanguages,
    mainOf,
    setEditing,
    closeTab,
    allLanguages,
    remote,
    openTab,
    get newTabButton() { return newTabButton; },
    set newTabButton(value: typeof newTabButton) { newTabButton = value; },
    drop,
    pill,
    pillReady,
    activeId,
    entered,
    editing,
    menuTrigger,
    menuId,
    labelOf,
    addLabel,
    newTabMenuOpen,
    menuOpen,
    popup,
  };
}
