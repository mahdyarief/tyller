import type { TabBarProps } from "./TabBar";
import { finishTabPointerGesture, tabDragStarted } from "@/features/tabs/tabPointerGesture";
import { workspaceAction } from "./workspaceAction";
import type { createTabBarState } from "./tabBarState";

export function createTabBarDrag(props: TabBarProps, tabState: ReturnType<typeof createTabBarState>) {
  const { setDrop, activate, tabs } = tabState;
  function startDrag(event: PointerEvent, id: number) {
    if (event.button !== 0 || tabState.drag) return;
    const target = event.currentTarget as HTMLElement;
    tabState.drag = {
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
    const cells = Array.from(tabState.list.querySelectorAll("[data-tab-id]"));
    const found = cells.findIndex((element) => {
      const rect = element.getBoundingClientRect();
      return clientX < rect.left + rect.width / 2;
    });
    return found < 0 ? cells.length : found;
  }
  function move(event: PointerEvent) {
    if (!tabState.drag || tabState.drag.pointerId !== event.pointerId) return;
    if (!tabState.drag.active) {
      if (!tabDragStarted(tabState.drag, event.clientX, event.clientY)) return;
      tabState.drag.active = true;
      tabState.previousUserSelect = document.body.style.userSelect;
      document.body.style.userSelect = "none";
    }
    event.preventDefault();
    const outside = props.cards?.dragOver(tabState.drag.fromId, pointOutside(event));
    setDrop(
      outside ? undefined : { id: tabState.drag.fromId, gap: gapAtX(event.clientX) },
    );
  }
  function pointOutside(event: PointerEvent) {
    const box = tabState.scroll.getBoundingClientRect();
    return event.clientY < box.top || event.clientY > box.bottom ||
      event.clientX < box.left || event.clientX > box.right
      ? { x: event.clientX, y: event.clientY }
      : undefined;
  }
  function endDrag(pointerId: number) {
    if (!tabState.drag || tabState.drag.pointerId !== pointerId) return;
    if (tabState.drag.active) props.cards?.dragOver(tabState.drag.fromId);
    const { target } = tabState.drag;
    tabState.drag = null;
    if (target.hasPointerCapture?.(pointerId))
      target.releasePointerCapture(pointerId);
    if (tabState.previousUserSelect !== undefined) {
      document.body.style.userSelect = tabState.previousUserSelect;
      tabState.previousUserSelect = undefined;
    }
    setDrop(undefined);
  }
  function finishDrag(event: PointerEvent) {
    const commit = finishTabPointerGesture(tabState.drag, event.pointerId, event.button);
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
      tabState.list
        .querySelector<HTMLButtonElement>(
          `[data-tab-id="${target.id}"] [role="tab"]`,
        )
        ?.focus();
    }
  }
  return {
    endDrag,
    startDrag,
    move,
    finishDrag,
    focusRelative,
  };
}
