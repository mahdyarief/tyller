import { useContext } from "solid-js";
import { OpenCoordinator } from "@/features/orchestration/coordinatorTab";
import type { TabBarProps } from "./TabBar";
import type { Tab_Serialize } from "@/core/commands";
import { defaultShellPath } from "@/features/terminal/lib/shells";
import type { MenuAction } from "@/ui/menu-items";
import { ArrowRight01Icon, BotIcon, Cancel01Icon, CancelCircleIcon, CombineIcon, ComputerTerminal02Icon, GitBranchIcon, LayoutTwoColumnIcon, LayoutTwoRowIcon, Globe02Icon, IncognitoIcon, PencilEdit02Icon } from "@hugeicons/core-free-icons";
import { type MainTab, mainTabAgent } from "./groupStrip";
import {
  ALL_LANGUAGES,
  EXPOSED_LANGUAGES,
  resolveDisplayName,
} from "./languageCatalog";
import { workspaceAction } from "./workspaceAction";
import type { createTabBarState, Popup } from "./tabBarState";

export function createTabBarMenus(props: TabBarProps, tabState: ReturnType<typeof createTabBarState>) {
  const openChat = useContext(OpenCoordinator);
  const { setPopup, setMenuOpen, setAllLanguages, tabs, mainOf, setEditing, closeTab, allLanguages, remote, openTab, drop } = tabState;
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
        props.onPickShell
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
      label: "Coordinator",
      icon: BotIcon,
      shortcut: props.shortcut?.("agents.togglePanel"),
      disabled: !openChat || !props.spaceId,
      select: () => openChat?.(),
    },
    {
      label: "Launch terminal agent",
      icon: BotIcon,
      endIcon: ArrowRight01Icon,
      disabled: !props.onLaunchAgents,
      select: () =>
        props.onLaunchAgents?.(() => {
          if (tabState.newTabButton.isConnected) openNewTabMenu(tabState.newTabButton);
        }, tabState.newTabButton),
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
  return {
    showGap,
    openEditorLanguages,
    editorLanguages,
    canClose,
    openTabContext,
    actionsFor,
    openNewTabMenu,
  };
}
