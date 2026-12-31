import type {
  CloseTarget,
  ShortcutId,
  SpaceMeta_Serialize,
  Tab_Serialize,
  TabGroup_Serialize as TabGroup,
  WorkspaceEnv,
} from "@/core/commands";
import { Icon } from "@/ui/icon";
import { MenuActions } from "@/ui/menu-items";
import { MenuPopup } from "@/ui/menu-popup";
import { Cancel01Icon, PlusSignIcon } from "@hugeicons/core-free-icons";
import { For, Show } from "solid-js";
import { InlineRename } from "../../ui/inline-rename";
import { DropIndicator, MainTabIcon } from "./TabBarIcons";
import type { TabAgents } from "./TabPresentation";
import { TabIcon, tabLabel } from "./TabPresentation";
import { createTabBarDrag } from "./tabBarDrag";
import { createTabBarMenus } from "./tabBarMenus";
import { createTabBarState } from "./tabBarState";
import { workspaceAction } from "./workspaceAction";

/**
 * One strip in two roles. With `groups` it is the top strip, an entry per main
 * tab; without, it is the row of sub tabs of one card.
 */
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
    names?: ReadonlyMap<number, string>;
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
  /** Installed shells for the Terminal submenu. */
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

export function TabBar(props: TabBarProps) {
  const tabState: ReturnType<typeof createTabBarState> = createTabBarState(
    props,
    (pointerId) => tabDrag.endDrag(pointerId),
  );
  const {
    activate,
    tabs,
    setPopup,
    setMenuOpen,
    mainOf,
    finishEditing,
    closeTab,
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
  } = tabState;
  const tabDrag: ReturnType<typeof createTabBarDrag> = createTabBarDrag(
    props,
    tabState,
  );
  const { endDrag, startDrag, move, finishDrag, focusRelative } = tabDrag;
  const tabMenus: ReturnType<typeof createTabBarMenus> = createTabBarMenus(
    props,
    tabState,
  );
  const {
    showGap,
    openEditorLanguages,
    editorLanguages,
    canClose,
    openTabContext,
    actionsFor,
    openNewTabMenu,
  } = tabMenus;

  return (
    <div
      ref={tabState.scroll}
      data-tab-strip={props.groups ? "main" : "card"}
      // A double-click on the row of a card maximizes the card, not the window.
      data-tauri-drag-region={props.groups ? "" : undefined}
      class={[
        "min-w-0 shrink scroll-pe-8 overflow-x-auto [-ms-overflow-style:none] [scrollbar-width:none] pointer-coarse:scroll-pe-10 [&::-webkit-scrollbar]:hidden",
        // On a phone the strip can be narrower than one name: see the tabs.
        // Preserve the Space switcher when Coordinator is visible.
        !!props.groups && "max-md:@container max-md:min-w-16 max-md:flex-1",
      ]}
    >
      <div class="flex w-max items-center gap-0.5">
        <div
          ref={tabState.list}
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
              const shortTitle = () =>
                props.compact && !props.groups && tab().kind === "terminal";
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
                      // Leave room for +.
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
                              title="Editor language"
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
                            title={labelOf(tab())}
                            aria-label={
                              shortTitle() ? labelOf(tab()) : undefined
                            }
                            aria-selected={active() ? "true" : "false"}
                            tabindex={
                              active() || (activeId() === null && index() === 0)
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
                              "flex h-full min-w-0 items-center gap-1.5 rounded-none py-1 font-medium whitespace-nowrap outline-none focus-visible:inset-ring-2 focus-visible:inset-ring-koma-accent",
                              !!props.groups &&
                                "@max-[136px]:max-w-[calc(100cqw-2.5rem)]",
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
                            <span class={["truncate", preview() && "italic"]}>
                              {shortTitle() ? tabLabel(tab()) : labelOf(tab())}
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
                              title="Close tab"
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
                          initial={tabLabel(tab())}
                          label="Rename tab"
                          class="w-28"
                          onCommit={(title) => {
                            void workspaceAction({
                              kind: "renameTab",
                              tabId: tab().id,
                              title,
                            });
                            finishEditing();
                          }}
                          onCancel={finishEditing}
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
            ref={tabState.newTabButton}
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
