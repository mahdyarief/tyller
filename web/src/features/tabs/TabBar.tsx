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
import {
  finishTabPointerGesture,
  type TabPointerGesture,
  tabDragStarted,
} from "@/features/tabs/tabPointerGesture";
import { Icon } from "@/ui/Icon";
import { defaultShellPath } from "@/features/terminal/lib/shells";
import { type MenuAction, MenuActions } from "@/ui/menu-items";
import { type MenuAnchor, MenuPopup } from "@/ui/menu-popup";
import {
  ArrowRight01Icon,
  BotIcon,
  Cancel01Icon,
  CancelCircleIcon,
  CombineIcon,
  ComputerTerminal02Icon,
  Folder01Icon,
  GitBranchIcon,
  LayoutTwoColumnIcon,
  LayoutTwoRowIcon,
  Globe02Icon,
  IncognitoIcon,
  PencilEdit02Icon,
  PlusSignIcon,
} from "@hugeicons/core-free-icons";
import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";
import { InlineRename } from "../../ui/InlineRename";
import {
  createMainTabNames,
  isPrivate,
  type MainTab,
  mainTabAgent,
  mainTabs,
} from "./groupStrip";
import {
  ALL_LANGUAGES,
  EXPOSED_LANGUAGES,
  resolveDisplayName,
} from "./languageCatalog";
import {
  AgentGlyph,
  type TabAgents,
  TabDot,
  TabIcon,
  tabLabel,
  tabsMark,
} from "./tabPresentation";
import { tabWheelPixels } from "./tabWheel";
import { workspaceAction } from "./workspaceAction";

type Popup = {
  anchor: MenuAnchor;
  class: string;
  itemClass?: string;
  actions: () => readonly MenuAction[];
};

/**
 * One strip in two roles. With `groups` it is the top strip, an entry per main
 * tab; without, it is the row of sub tabs of one card.
 */
export function TabBar(props: {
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
}) {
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
  function startDrag(event: PointerEvent, id: number) {
    if (event.button !== 0 || drag) return;
    const target = event.currentTarget as HTMLElement;
    drag = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: props.cards ? event.clientY : undefined,
      fromId: id,
      active: false,
      target,
    };
    target.setPointerCapture?.(event.pointerId);
  }
  function gapAtX(clientX: number) {
    const cells = Array.from(list.querySelectorAll("[data-tab-id]"));
    const found = cells.findIndex((element) => {
      const rect = element.getBoundingClientRect();
      return clientX < rect.left + rect.width / 2;
    });
    return found < 0 ? cells.length : found;
  }
  function move(event: PointerEvent) {
    if (!drag || drag.pointerId !== event.pointerId) return;
    if (!drag.active) {
      if (!tabDragStarted(drag, event.clientX, event.clientY)) return;
      drag.active = true;
      previousUserSelect = document.body.style.userSelect;
      document.body.style.userSelect = "none";
    }
    event.preventDefault();
    const outside = props.cards?.dragOver(drag.fromId, pointOutside(event));
    setDrop(
      outside ? undefined : { id: drag.fromId, gap: gapAtX(event.clientX) },
    );
  }
  function pointOutside(event: PointerEvent) {
    const box = scroll.getBoundingClientRect();
    return event.clientY < box.top || event.clientY > box.bottom ||
      event.clientX < box.left || event.clientX > box.right
      ? { x: event.clientX, y: event.clientY }
      : undefined;
  }
  function endDrag(pointerId: number) {
    if (!drag || drag.pointerId !== pointerId) return;
    if (drag.active) props.cards?.dragOver(drag.fromId);
    const { target } = drag;
    drag = null;
    if (target.hasPointerCapture?.(pointerId))
      target.releasePointerCapture(pointerId);
    if (previousUserSelect !== undefined) {
      document.body.style.userSelect = previousUserSelect;
      previousUserSelect = undefined;
    }
    setDrop(undefined);
  }
  function finishDrag(event: PointerEvent) {
    const commit = finishTabPointerGesture(drag, event.pointerId, event.button);
    if (!commit) return;
    const gap = commit.reorder ? gapAtX(event.clientX) : null;
    const outside = commit.reorder ? pointOutside(event) : undefined;
    endDrag(event.pointerId);
    if (outside && props.cards?.dropAt(commit.tabId, outside)) return;
    if (gap === null) {
      activate(commit.tabId);
      return;
    }
    const index = tabs().findIndex((tab) => tab.id === commit.tabId);
    if (index < 0 || gap === index || gap === index + 1) return;
    // The gap of `reorderTabByGap` counts all tabs of the Space, not this row's.
    if (props.cards) {
      const next = tabs()[gap];
      const target = next ?? tabs()[gap - 1];
      if (target)
        props.cards.place(commit.tabId, target.id, next ? "before" : "after");
    } else
      void workspaceAction({
        kind: props.groups ? "reorderWorkspaceByGap" : "reorderTabByGap",
        tabId: commit.tabId,
        gap,
      });
  }
  function focusRelative(event: KeyboardEvent, id: number) {
    const index = tabs().findIndex((tab) => tab.id === id);
    const size = tabs().length;
    const next =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? size - 1
          : event.key === "ArrowLeft"
            ? index - 1
            : event.key === "ArrowRight"
              ? index + 1
              : null;
    if (next === null) return;
    event.preventDefault();
    const target = tabs()[(next + size) % size];
    if (target) {
      activate(target.id);
      list
        .querySelector<HTMLButtonElement>(
          `[data-tab-id="${target.id}"] [role="tab"]`,
        )
        ?.focus();
    }
  }
  function openMenu(popup: Popup) {
    setPopup(popup);
    setMenuOpen(true);
  }

  function openTabContext(
    trigger: HTMLElement,
    actions: Popup["actions"],
    point?: { x: number; y: number },
    initialFocus?: "first" | "last",
  ) {
    const bounds = trigger.getBoundingClientRect();
    openMenu({
      anchor: {
        trigger,
        x: point?.x ?? bounds.left,
        y: point?.y ?? bounds.bottom,
        initialFocus,
      },
      actions,
      class: "[--menu-content-min-width:8rem] p-1",
    });
  }

  function openEditorLanguages(
    trigger: HTMLElement,
    actions: Popup["actions"],
    initialFocus?: "first" | "last",
  ) {
    setAllLanguages(false);
    openMenu({
      anchor: {
        trigger,
        initialFocus,
        align: "start",
        sideOffset: 6,
        alignOffset: -4,
      },
      actions,
      class:
        "[--menu-content-max-height:18.75rem] w-48 overflow-y-auto rounded-lg border border-border/40 bg-popover p-1 shadow-lg",
    });
  }

  function openNewTabMenu(
    trigger: HTMLElement,
    initialFocus?: "first" | "last",
  ) {
    props.onOpenNewTabMenu?.();
    openMenu({
      anchor: { trigger, initialFocus, align: "start" },
      actions: newActions,
      class: "[--menu-content-min-width:15rem]",
      itemClass: "tyller-new-tab-item",
    });
  }
  const total = () => props.cards?.total ?? tabs().length;
  // As the state: only these may leave a Space without tabs.
  const leavesEmpty = (tab: Tab_Serialize) =>
    tab.kind === "git-history" || tab.kind === "review";
  const canClose = (tab: Tab_Serialize) =>
    (mainOf(tab.id)?.tabs.length ?? 1) === 1 &&
    (total() > 1 || leavesEmpty(tab));
  function mainActions(main: MainTab): MenuAction[] {
    const closeAll: MenuAction = {
      label: "Close all",
      icon: CancelCircleIcon,
      disabled: tabs().length < 2 && !main.tabs.every(leavesEmpty),
      select: () => props.onClose({ kind: "group", tabId: main.id }),
    };
    return main.tabs[0].kind === "terminal" && !mainTabAgent(main)
      ? [
          {
            label: "Rename",
            icon: PencilEdit02Icon,
            select: () => setEditing(main.id),
          },
          { label: "Close actions", kind: "separator" },
          closeAll,
        ]
      : [closeAll];
  }
  function actionsFor(tab: Tab_Serialize): MenuAction[] {
    const main = mainOf(tab.id);
    if (main) return mainActions(main);
    const index = tabs().findIndex((entry) => entry.id === tab.id);
    const actions: MenuAction[] = [];
    if (tab.kind === "terminal") {
      actions.push({
        label: "Rename",
        icon: PencilEdit02Icon,
        select: () => setEditing(tab.id),
      });
      if (canClose(tab))
        actions.push({ label: "Close actions", kind: "separator" });
    }
    if (canClose(tab))
      actions.push({
        label: "Close",
        icon: Cancel01Icon,
        select: () => closeTab(tab.id),
      });
    const cards = props.cards;
    if (cards) {
      actions.push(
        {
          label: "Split right",
          icon: LayoutTwoColumnIcon,
          disabled: !cards.canSplit,
          select: () => cards.split(tab.id, "right"),
        },
        {
          label: "Split down",
          icon: LayoutTwoRowIcon,
          disabled: !cards.canSplit,
          select: () => cards.split(tab.id, "down"),
        },
      );
      if (cards.many)
        actions.push({
          label: "Move to the next card",
          icon: ArrowRight01Icon,
          select: () => cards.toNextCard(tab.id),
        });
      if (cards.join)
        actions.push({
          label: "Join cards",
          icon: CombineIcon,
          select: () => cards.join?.(tab.id),
        });
      actions.push({ label: "separator", kind: "separator" });
    }
    actions.push(
      {
        label: "Close tabs to the right",
        icon: ArrowRight01Icon,
        disabled: index >= tabs().length - 1,
        select: () => props.onClose({ kind: "tabsToRight", anchorId: tab.id }),
      },
      {
        label: "Close other tabs",
        icon: CancelCircleIcon,
        disabled: tabs().length <= 1,
        select: () => props.onClose({ kind: "otherTabs", anchorId: tab.id }),
      },
    );
    return actions;
  }
  function editorLanguages(tab: Tab_Serialize): MenuAction[] {
    if (tab.kind !== "editor") return [];
    const choose = (language: string | null) => {
      void workspaceAction({
        kind: "setOverrideLanguage",
        tabId: tab.id,
        language,
      });
    };
    return [
      {
        id: "auto",
        label: "Auto Detect",
        file: tab.title,
        detail: `Mode: ${resolveDisplayName(tab.title)}`,
        checked: !tab.overrideLanguage,
        kind: "radio",
        select: () => choose(null),
      },
      {
        id: "language-toggle",
        label: allLanguages() ? "↑ Fewer languages" : "↓ All languages",
        keepOpen: true,
        class: "text-koma-dim hover:text-koma-fg",
        select: () => setAllLanguages((previous) => !previous),
      },
      { label: "Available languages", kind: "separator" },
      ...(allLanguages() ? ALL_LANGUAGES : EXPOSED_LANGUAGES).map(
        ({ ext, name }) => ({
          id: ext,
          label: name,
          file: `dummy.${ext}`,
          checked: tab.overrideLanguage === ext,
          kind: "radio" as const,
          select: () => choose(ext),
        }),
      ),
    ];
  }
  const inThisCard = (action: MenuAction): MenuAction => ({
    ...action,
    submenu: action.submenu?.map(inThisCard),
    select:
      action.select &&
      (() => void props.cards?.use().then(() => action.select?.())),
  });
  const newActions = () =>
    props.cards ? newTabActions().map(inThisCard) : newTabActions();
  const newTabActions = (): MenuAction[] => [
    {
      label: "Terminal",
      shortcut: props.shortcut?.("tab.new"),
      icon: ComputerTerminal02Icon,
      submenuClass: "[--menu-content-min-width:14rem]",
      submenu:
        props.spaceEnv?.kind !== "wsl" &&
        (props.shells?.length ?? 0) > (props.spaceEnv?.kind === "ssh" ? 0 : 1) &&
        !!props.onPickShell
          ? props.shells!.map((shell) => ({
              label: shell.name,
              title: shell.path,
              disabled: !props.onPickShell,
              shortcut:
                props.spaceEnv?.kind !== "ssh" && shell.path ===
                defaultShellPath(props.shells!, props.terminalShell ?? "")
                  ? "Default"
                  : !shell.integrated
                    ? "No blocks"
                    : undefined,
              select: () => props.onPickShell?.(shell.path),
            }))
          : undefined,
      select: () =>
        remote && props.onNewTab
          ? props.onNewTab("terminal")
          : openTab({ kind: "terminal", blocks: false, private: false }),
    },
    {
      label: "Blocks",
      shortcut: props.shortcut?.("tab.newBlock"),
      icon: ComputerTerminal02Icon,
      select: () =>
        remote && props.onNewTab
          ? props.onNewTab("blocks")
          : openTab({ kind: "terminal", blocks: true, private: false }),
    },
    // /app/ lists the same items; those the browser cannot open stay idle.
    {
      label: "Agents",
      icon: BotIcon,
      endIcon: ArrowRight01Icon,
      disabled: !props.onLaunchAgents,
      select: () =>
        props.onLaunchAgents?.(() => {
          if (newTabButton.isConnected) openNewTabMenu(newTabButton);
        }, newTabButton),
    },
    {
      label: "Privacy",
      shortcut: props.shortcut?.("tab.newPrivate"),
      icon: IncognitoIcon,
      select: () => openTab({ kind: "terminal", blocks: false, private: true }),
    },
    {
      label: "Editor",
      shortcut: props.shortcut?.("tab.newEditor"),
      icon: PencilEdit02Icon,
      disabled: !props.onNewEditor,
      select: () => props.onNewEditor?.(),
    },
    {
      label: "Preview",
      shortcut: props.shortcut?.("tab.newPreview"),
      icon: Globe02Icon,
      select: () => openTab({ kind: "preview", url: "" }),
    },
    {
      label: "Git Graph",
      icon: GitBranchIcon,
      disabled: !props.onNewGitGraph,
      select: () => props.onNewGitGraph?.(),
    },
  ];
  const showGap = (gap: number) => {
    const target = drop();
    if (target?.gap !== gap) return false;
    const index = tabs().findIndex((tab) => tab.id === target.id);
    return gap !== index && gap !== index + 1;
  };

  return (
    <div
      ref={scroll}
      // A double-click on the row of a card maximizes the card, not the window.
      data-tauri-drag-region={props.groups ? "" : undefined}
      class={[
        "min-w-0 shrink scroll-pe-8 overflow-x-auto [-ms-overflow-style:none] [scrollbar-width:none] pointer-coarse:scroll-pe-10 [&::-webkit-scrollbar]:hidden",
        // On a phone the strip can be narrower than one name: see the tabs.
        // Room for a name like OpenCode with its icon and the +; the name of the
        // Space gives way to it.
        !!props.groups && "max-md:@container max-md:min-w-34 max-md:flex-1",
      ]}
    >
      <div class="flex w-max items-center gap-0.5">
        <div
          ref={list}
          role="tablist"
          aria-label={props.groups ? "Main tabs" : "Workspace tabs"}
          class="relative inline-flex h-7 w-max items-center gap-0.5 p-0"
        >
          <span
            aria-hidden="true"
            data-tab-pill=""
            class={[
              "pointer-events-none absolute left-0 top-1/2 h-7 bg-koma-active",
              props.groups
                ? "rounded-md"
                : "rounded-none border-t-2 border-koma-accent",
            ]}
            style={
              pill()
                ? {
                    width: `${pill()?.width}px`,
                    transform: `translate(${pill()?.left}px, -50%)`,
                    "transition-property": pillReady()
                      ? "transform, width"
                      : "none",
                    "transition-duration": "var(--dur-base)",
                    "transition-timing-function": "var(--ease-premium)",
                  }
                : { opacity: 0 }
            }
          />
          <For each={tabs()} keyed={(tab) => tab.id}>
            {(tab, index) => {
              const active = () => tab().id === activeId();
              const main = () => mainOf(tab().id);
              const preview = () => {
                const item = tab();
                return (
                  !main() &&
                  (item.kind === "editor" || item.kind === "git-diff") &&
                  item.preview
                );
              };
              const dirty = () => {
                const item = tab();
                return (main()?.tabs ?? [item]).some(
                  (each) => each.kind === "editor" && each.dirty,
                );
              };
              return (
                <>
                  <Show when={showGap(index())}>
                    <DropIndicator />
                  </Show>
                  <div
                    role="presentation"
                    data-tab-id={tab().id}
                    data-tab-active={active() ? "true" : undefined}
                    class={[
                      "group relative z-[1] flex h-7 shrink-0 items-center rounded-none text-xs transition-colors",
                      // The name ends before the + (40 px), not under it.
                      !!main() && "max-md:max-w-[calc(100cqw-40px)]",
                      active()
                        ? "text-koma-fg"
                        : "text-koma-dim hover:bg-koma-hover hover:text-koma-fg",
                      drop()?.id === tab().id && "opacity-50",
                      entered() && !entered()?.has(tab().id) && "tyller-tab-in",
                    ]}
                  >
                    <Show
                      when={editing() === tab().id}
                      fallback={
                        <>
                          <Show when={!main() && tab().kind === "editor"}>
                            <button
                              type="button"
                              aria-label="Editor language"
                              aria-haspopup="menu"
                              aria-expanded={
                                menuTrigger()?.dataset.tabLanguage ===
                                String(tab().id)
                                  ? "true"
                                  : "false"
                              }
                              aria-controls={
                                menuTrigger()?.dataset.tabLanguage ===
                                String(tab().id)
                                  ? menuId
                                  : undefined
                              }
                              data-tab-language={tab().id}
                              class="ms-2 flex shrink-0 items-center rounded-md hover:bg-koma-hover"
                              onClick={(event) => {
                                openEditorLanguages(event.currentTarget, () =>
                                  editorLanguages(tab()),
                                );
                              }}
                              onKeyDown={(event) => {
                                if (
                                  event.key !== "ArrowDown" &&
                                  event.key !== "ArrowUp"
                                )
                                  return;
                                event.preventDefault();
                                openEditorLanguages(
                                  event.currentTarget,
                                  () => editorLanguages(tab()),
                                  event.key === "ArrowUp" ? "last" : "first",
                                );
                              }}
                            >
                              <TabIcon tab={tab()} agents={props.agents} />
                            </button>
                          </Show>
                          <button
                            type="button"
                            role="tab"
                            aria-selected={active() ? "true" : "false"}
                            tabindex={
                              active() ||
                              (activeId() === null && index() === 0)
                                ? 0
                                : -1
                            }
                            onPointerDown={(event) =>
                              startDrag(event, tab().id)
                            }
                            onPointerMove={move}
                            onPointerUp={finishDrag}
                            onPointerCancel={(event) =>
                              endDrag(event.pointerId)
                            }
                            onLostPointerCapture={(event) =>
                              endDrag(event.pointerId)
                            }
                            onMouseDown={(event) => {
                              if (event.button <= 1) event.preventDefault();
                              if (event.button !== 1) return;
                              // On Linux the release pastes the selection into
                              // the focused terminal, wherever the pointer is.
                              window.addEventListener(
                                "mouseup",
                                (release) => release.preventDefault(),
                                { capture: true, once: true },
                              );
                              // Some webviews never send auxclick for a middle press.
                              if (canClose(tab())) closeTab(tab().id);
                            }}
                            onClick={(event) => {
                              if (event.detail === 0) activate(tab().id);
                            }}
                            onDblClick={() => {
                              if (preview())
                                void workspaceAction({
                                  kind: "pinTab",
                                  tabId: tab().id,
                                });
                            }}
                            onContextMenu={(event) => {
                              event.preventDefault();
                              const usePointer =
                                event.clientX !== 0 || event.clientY !== 0;
                              openTabContext(
                                event.currentTarget,
                                () => actionsFor(tab()),
                                usePointer
                                  ? { x: event.clientX, y: event.clientY }
                                  : undefined,
                              );
                            }}
                            onKeyDown={(event) => {
                              if (
                                event.key === "ContextMenu" ||
                                (event.key === "F10" && event.shiftKey)
                              ) {
                                event.preventDefault();
                                openTabContext(
                                  event.currentTarget,
                                  () => actionsFor(tab()),
                                  undefined,
                                  "first",
                                );
                              } else focusRelative(event, tab().id);
                            }}
                            class={[
                              "flex h-full min-w-0 items-center gap-1.5 rounded-none py-1 font-medium whitespace-nowrap outline-none focus-visible:ring-2 focus-visible:ring-koma-accent/60",
                              props.compact
                                ? "max-w-48 px-1.5"
                                : canClose(tab())
                                  ? "max-w-80 ps-2 pe-1"
                                  : "max-w-80 px-2",
                              !main() && tab().kind === "editor" && "ps-1.5",
                            ]}
                          >
                            <Show
                              when={main()}
                              fallback={
                                <Show when={tab().kind !== "editor"}>
                                  <TabIcon tab={tab()} agents={props.agents} />
                                </Show>
                              }
                            >
                              {(item) => (
                                <MainTabIcon
                                  main={item()}
                                  agents={props.agents}
                                />
                              )}
                            </Show>
                            <span
                              class={[
                                "truncate",
                                preview() && "italic",
                              ]}
                            >
                              {labelOf(tab())}
                            </span>
                            <Show when={dirty()}>
                              <span
                                role="img"
                                aria-label="Unsaved changes"
                                class="size-1.5 shrink-0 rounded-full bg-koma-accent"
                              />
                            </Show>
                          </button>
                          <Show when={canClose(tab())}>
                            <button
                              type="button"
                              tabindex={-1}
                              aria-label="Close tab"
                              class={[
                                "mr-1 rounded-md p-0.5 opacity-0 transition-opacity hover:bg-koma-hover hover:opacity-100 group-hover:opacity-60 group-focus-within:opacity-60 pointer-coarse:p-1.5 pointer-coarse:opacity-60",
                                // The name needs the room; its sub tab below has the same button.
                                !!main() && "max-md:hidden",
                              ]}
                              onClick={() => closeTab(tab().id)}
                            >
                              <Icon
                                icon={Cancel01Icon}
                                size={11}
                                strokeWidth={2}
                              />
                            </button>
                          </Show>
                        </>
                      }
                    >
                      <div class="flex h-7 items-center gap-1.5 rounded-none bg-koma-active px-2 text-koma-fg">
                        <TabIcon tab={tab()} agents={props.agents} />
                        <InlineRename
                          initial={labelOf(tab())}
                          label="Rename tab"
                          class="w-28"
                          onCommit={(title) => {
                            void workspaceAction({
                              kind: "renameTab",
                              tabId: tab().id,
                              title,
                            });
                            setEditing(undefined);
                          }}
                          onCancel={() => setEditing(undefined)}
                        />
                      </div>
                    </Show>
                  </div>
                </>
              );
            }}
          </For>
          <Show when={showGap(tabs().length)}>
            <DropIndicator />
          </Show>
        </div>
        {/* Stays at the right edge while the tabs scroll under it. */}
        <div class="sticky right-0 z-10 shrink-0 bg-koma-panel pl-1">
          <button
            type="button"
            ref={newTabButton}
            title={addLabel()}
            aria-label={addLabel()}
            aria-haspopup={props.groups ? undefined : "menu"}
            disabled={
              props.spaceId === null || (!!props.groups && !props.onNewGroup)
            }
            class={[
              "flex size-6 shrink-0 items-center justify-center rounded-md text-koma-dim transition-colors hover:bg-koma-hover hover:text-koma-fg pointer-coarse:w-9",
              !!props.groups && "bg-koma-hover",
            ]}
            aria-expanded={
              props.groups ? undefined : newTabMenuOpen() ? "true" : "false"
            }
            aria-controls={newTabMenuOpen() ? menuId : undefined}
            onClick={(event) => {
              if (!props.groups) openNewTabMenu(event.currentTarget);
              else props.onNewGroup?.();
            }}
            onKeyDown={(event) => {
              if (props.groups) return;
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                openNewTabMenu(event.currentTarget, "first");
                return;
              }
              if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
              event.preventDefault();
              openNewTabMenu(
                event.currentTarget,
                event.key === "ArrowUp" ? "last" : "first",
              );
            }}
          >
            <Icon icon={PlusSignIcon} size={14} strokeWidth={2} />
          </button>
        </div>
      </div>
      <MenuPopup
        id={menuId}
        anchor={menuOpen() ? popup()?.anchor : undefined}
        class={popup()?.class}
        onClose={() => setMenuOpen(false)}
        onExit={() => setPopup(undefined)}
      >
        {() => (
          <MenuActions
            actions={() => popup()?.actions() ?? []}
            itemClass={popup()?.itemClass}
          />
        )}
      </MenuPopup>
    </div>
  );
}

function DropIndicator() {
  return (
    <span
      aria-hidden="true"
      class="pointer-events-none z-10 h-5 w-0.5 shrink-0 rounded-full bg-koma-accent"
    />
  );
}

function MainTabIcon(props: {
  main: MainTab;
  agents?: TabAgents;
}) {
  const tab = () => props.main.tabs[0];
  const mark = () => tabsMark(props.agents, props.main.tabs);
  return (
    <span class="relative inline-flex shrink-0">
      <Show
        when={mainTabAgent(props.main)}
        fallback={
          <Show
            when={isPrivate(tab())}
            fallback={<Icon icon={Folder01Icon} size={14} strokeWidth={2} />}
          >
            <TabIcon tab={tab()} />
          </Show>
        }
      >
        {(agent) => <AgentGlyph agent={agent()} size={14} />}
      </Show>
      <Show when={mark()}>{(state) => <TabDot mark={state()} />}</Show>
    </span>
  );
}
