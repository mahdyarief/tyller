import { workspaceAction } from "@/features/tabs";
import Panel from "@/ui/anchored-popover";
import {
  bringBackSpace,
  openSpaceInWindow,
  transfer,
} from "./lib/spaceWindowActions";
import { Icon } from "@/ui/icon";
import { InlineRename } from "@/ui/inline-rename";
import { Kbd } from "@/ui/kbd";
import {
  ArrowDown01Icon,
  ArrowLeft02Icon,
  ArrowRight01Icon,
  ArrowUpRight02Icon,
  Cancel01Icon,
  Delete02Icon,
  Folder01Icon,
  FolderAddIcon,
  PencilEdit02Icon,
  PlusSignIcon,
  Search01Icon,
} from "@hugeicons/core-free-icons";
import { Portal } from "@solidjs/web";
import { For, Show, untrack } from "solid-js";
import {
  relayDeviceId,
  isRemoteWindowLabel,
  isHomeWindow,
} from "./lib/windows";
import { createSpaceList, edgeFor, draggingLabel } from "./spaceListState";
import type { SpaceListProps } from "./spaceListState";
import { ConnectedSpace, DropLine, SpaceAvatar, RowAction, TabRow } from "./SpaceListRows";

export default function SpaceList(props: SpaceListProps) {
  const spaceState: ReturnType<typeof createSpaceList> = createSpaceList(props);
  const { close, state, search, setSearch, visibleSpaces, windowLabel, dragging, editing, drop, start, move, setDragging, setDrop, setOverlay, setActive, setEditing, changeFolder, remote, jumpTo, createSpace, openFolder, overlay } = spaceState;

  function finish(event: PointerEvent, activate?: () => void) {
    if (!spaceState.drag || event.pointerId !== spaceState.drag.pointer) return;
    const { source, target, active } = spaceState.drag;
    spaceState.drag = undefined;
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

  return (
    <>
      <Panel
        anchor={props.trigger}
        id={props.id}
        label="Spaces"
        onClose={close}
        offset={6}
        class="w-[20rem] gap-0 p-1.5"
      >
        <div ref={spaceState.panel}>
          <div class="flex items-center justify-between px-1.5 pb-1.5 pt-0.5">
            <span class="text-xs font-semibold text-foreground">Spaces</span>
            <Show when={state.shortcut}>
              <Kbd class="h-5 bg-muted/70 text-[10px]">{state.shortcut}</Kbd>
            </Show>
          </div>
          <div class="relative px-1.5 pb-1.5">
            <Icon
              icon={Search01Icon}
              size={13}
              strokeWidth={1.75}
              class="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-muted-foreground/60"
            />
            <input
              type="search"
              value={search()}
              placeholder="Search spaces…"
              aria-label="Search spaces"
              class="h-7 w-full rounded-md border border-input/60 bg-muted/40 pl-7 pr-7 text-xs text-foreground placeholder:text-muted-foreground/60 transition-colors focus:border-ring focus:bg-background focus:outline-none"
              onInput={(event) => setSearch(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape") {
                  event.preventDefault();
                  setSearch("");
                }
              }}
            />
            <Show when={search()}>
              <button
                type="button"
                class="absolute right-3.5 top-1/2 -translate-y-1/2 rounded-md p-0.5 text-muted-foreground/70 transition-colors hover:text-foreground"
                title="Clear search"
                onClick={() => setSearch("")}
              >
                <Icon icon={Cancel01Icon} size={11} strokeWidth={2} />
              </button>
            </Show>
          </div>
          <div class="-mx-0.5 max-h-[60vh] overflow-y-auto px-0.5">
            <For each={visibleSpaces()} keyed={(space) => space.id}>
              {(space) => {
                const id = untrack(() => space().id);
                const host = () => space().view ?? "main";
                const here = () => host() === windowLabel();
                const status = () => {
                  if (transfer(id) === "opening")
                    return "Opening in a focus window…";
                  if (transfer(id) === "returning")
                    return "Bringing its tabs back…";
                  if (!here()) {
                    if (!isRemoteWindowLabel(host()))
                      return "Opened in a focus window";
                    return relayDeviceId(host()) ===
                      relayDeviceId(windowLabel())
                      ? "Open in another tab"
                      : "Open on another device";
                  }
                  return dragging()?.kind === "tab"
                    ? "Drop to move here"
                    : "No tabs";
                };
                const isActive = () => state.activeId === id;
                const expanded = () => props.expanded().has(id);
                const isEditing = () => editing() === id;
                const line = () => edgeFor(drop(), "space", id);
                const moveTarget = () =>
                  drop()?.kind === "into" && drop()?.id === id;
                const highlight = () =>
                  dragging()?.kind === "space" && dragging()?.id === id;
                return (
                  <ConnectedSpace
                    id={id}
                    here={here()}
                    view={isActive() ? state.activeView : undefined}
                  >
                    {(tabs) => (
                      <div class={["relative", highlight() && "opacity-50"]}>
                        <Show when={line()}>
                          {(edge) => <DropLine edge={edge()} />}
                        </Show>
                        <div
                          data-drop="space"
                          data-space-id={id}
                          class={[
                            "group relative flex select-none items-center gap-1.5 rounded-md px-1.5 py-1.5 transition-colors",
                            moveTarget()
                              ? "bg-primary/10 ring-1 ring-inset ring-primary/40"
                              : isActive()
                                ? "bg-accent"
                                : "hover:bg-accent/50",
                          ]}
                        >
                          <button
                            type="button"
                            aria-label={expanded() ? "Collapse" : "Expand"}
                            aria-expanded={expanded() ? "true" : "false"}
                            class="flex size-4 shrink-0 items-center justify-center rounded-md text-muted-foreground/60 hover:text-foreground"
                            onClick={() => props.toggle(id)}
                          >
                            <Icon
                              icon={
                                expanded() ? ArrowDown01Icon : ArrowRight01Icon
                              }
                              size={13}
                              strokeWidth={2}
                            />
                          </button>
                          <SpaceAvatar space={space()} active={isActive()} />
                          <Show
                            when={isEditing()}
                            fallback={
                              <div class="min-w-0 flex-1">
                                <button
                                  type="button"
                                  aria-current={isActive() ? "true" : undefined}
                                  class="min-w-0 w-full cursor-pointer truncate rounded-md text-left text-xs font-medium text-foreground outline-none focus-visible:ring-2 focus-visible:ring-primary/40"
                                  onPointerDown={(event) =>
                                    start(event, { kind: "space", id })
                                  }
                                  onPointerMove={move}
                                  onPointerUp={(event) =>
                                    finish(event, () => setActive(id))
                                  }
                                  onPointerCancel={finish}
                                  onLostPointerCapture={finish}
                                  onClick={(event) => {
                                    if (event.detail === 0) setActive(id);
                                  }}
                                >
                                  {space().name}
                                </button>
                                <Show when={space().root}>
                                  <div
                                    class="truncate text-[10px] text-muted-foreground/70"
                                    title={space().root ?? undefined}
                                  >
                                    {space().root}
                                  </div>
                                </Show>
                              </div>
                            }
                          >
                            <InlineRename
                              initial={space().name}
                              label="Rename space"
                              class="ml-0.5 flex-1"
                              onCommit={(name) => {
                                if (name)
                                  void workspaceAction({
                                    kind: "renameSpace",
                                    spaceId: id,
                                    name,
                                  });
                                setEditing(undefined);
                              }}
                              onCancel={() => setEditing(undefined)}
                            />
                          </Show>
                          <Show when={!isEditing()}>
                            <Show when={here() && !transfer(id) && tabs()}>
                              <span class="shrink-0 px-1 text-[10px] tabular-nums text-muted-foreground/50">
                                {tabs()?.length}
                              </span>
                            </Show>
                            <Show when={transfer(id)}>
                              <span
                                aria-live="polite"
                                class="flex shrink-0 items-center gap-1 px-1 text-[10px] text-muted-foreground"
                              >
                                <span class="size-3 animate-spin rounded-full border-2 border-current border-t-transparent" />
                                {transfer(id) === "opening"
                                  ? "Opening…"
                                  : "Returning…"}
                              </span>
                            </Show>
                            <div class="flex shrink-0 items-center gap-0.5">
                              <RowAction
                                icon={PencilEdit02Icon}
                                label="Rename space"
                                onClick={() => setEditing(id)}
                              />
                              <RowAction
                                icon={Folder01Icon}
                                label={
                                  space().root
                                    ? "Change workspace folder"
                                    : "Set workspace folder"
                                }
                                onClick={() => changeFolder(id)}
                              />
                              <Show when={!remote && windowLabel() === "main"}>
                                <RowAction
                                  icon={ArrowUpRight02Icon}
                                  label={
                                    (space().view ?? "main") === windowLabel()
                                      ? "Open in new window"
                                      : "Focus window"
                                  }
                                  disabled={Boolean(transfer(id))}
                                  onClick={() =>
                                    void openSpaceInWindow({
                                      space: space(),
                                      spaces: state.spaces,
                                      windowLabel: windowLabel(),
                                    })
                                  }
                                />
                              </Show>
                              <Show
                                when={
                                  (space().view ?? "main") !== windowLabel() &&
                                  isHomeWindow(windowLabel())
                                }
                              >
                                <RowAction
                                  icon={ArrowLeft02Icon}
                                  label="Bring back to this window"
                                  disabled={Boolean(transfer(id))}
                                  onClick={() =>
                                    void bringBackSpace(space(), windowLabel())
                                  }
                                />
                              </Show>
                              <RowAction
                                icon={PlusSignIcon}
                                label="New tab"
                                onClick={() =>
                                  !here()
                                    ? setActive(id)
                                    : void workspaceAction({
                                        kind: "openTab",
                                        spaceId: id,
                                        activate: false,
                                        tab: {
                                          kind: "terminal",
                                          cwd: space().root,
                                          blocks: false,
                                          private: false,
                                        },
                                      })
                                }
                              />
                              <Show
                                when={
                                  isHomeWindow(windowLabel()) &&
                                  state.spaces.length > 1
                                }
                              >
                                <RowAction
                                  icon={Delete02Icon}
                                  label="Delete space"
                                  destructive
                                  onClick={() =>
                                    state.onClose({
                                      kind: "space",
                                      spaceId: id,
                                    })
                                  }
                                />
                              </Show>
                            </div>
                          </Show>
                        </div>
                        <Show when={expanded()}>
                          <div
                            class="flex flex-col gap-px py-0.5 pl-10 pr-0.5"
                            data-drop="space"
                            data-space-id={id}
                          >
                            <For each={tabs() ?? []} keyed={(tab) => tab.id}>
                              {(tab) => (
                                <TabRow
                                  tab={tab()}
                                  agents={state.agents}
                                  dragging={dragging()}
                                  drop={drop()}
                                  onStart={(event) =>
                                    start(event, {
                                      kind: "tab",
                                      id: tab().id,
                                      spaceId: id,
                                    })
                                  }
                                  onMove={move}
                                  onEnd={finish}
                                  onJump={() => jumpTo(id, tab().id)}
                                  onClose={() =>
                                    state.onClose({
                                      kind: "tab",
                                      tabId: tab().id,
                                    })
                                  }
                                />
                              )}
                            </For>
                            <Show when={!tabs()?.length}>
                              <span class="px-2 py-1 text-[10.5px] text-muted-foreground/50">
                                {tabs() || transfer(id) ? status() : "Loading tabs…"}
                              </span>
                            </Show>
                          </div>
                        </Show>
                      </div>
                    )}
                  </ConnectedSpace>
                );
              }}
            </For>
          </div>
          <Show when={isHomeWindow(windowLabel())}>
            <div class="mt-1.5 border-t border-border/60 pt-1.5">
              <button
                type="button"
                onClick={createSpace}
                class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-muted-foreground transition-colors hover:bg-accent/60 hover:text-foreground"
              >
                <Icon icon={PlusSignIcon} size={14} strokeWidth={1.75} />
                <span>New space</span>
              </button>
              <button
                type="button"
                onClick={openFolder}
                class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-muted-foreground transition-colors hover:bg-accent/60 hover:text-foreground"
              >
                <Icon icon={FolderAddIcon} size={14} strokeWidth={1.75} />
                <span>Open folder as space…</span>
              </button>
            </div>
          </Show>
        </div>
      </Panel>
      <Portal>
        <Show when={overlay()}>
          {(pos) => (
            <div
              class="pointer-events-none fixed z-[60] rounded-md border border-border bg-popover px-2 py-1.5 text-xs font-medium shadow-lg"
              aria-hidden="true"
              style={{ left: `${pos().x}px`, top: `${pos().y}px` }}
            >
              {draggingLabel(dragging(), state)}
            </div>
          )}
        </Show>
      </Portal>
    </>
  );
}
