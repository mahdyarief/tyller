import { createEffect, createSignal } from "solid-js";
import { commands } from "@/core/commands";
import { coordinatorUrl, isCoordinator } from "@/features/orchestration/coordinatorTab";
import { reportError } from "./close";
import type { AppPanes } from "./AppPanes";

export function createCoordinatorTab(app: AppPanes, panelCovers: () => boolean) {
  const { panelContext, space, closePanel, setDrawer, focusTab } = app;
  const opening = new Map<string, number | undefined>();
  // The command can resolve before the Space topic publishes its new tabs.
  createEffect(() => {
    const key = panelContext()?.key;
    const id = space()?.tabs.find(isCoordinator)?.id;
    return key && id != null ? key : undefined;
  }, (key) => {
    if (key) opening.delete(key);
  });
  const [focusRequest, requestFocus] = createSignal(1);
  function openChat() {
    const context = panelContext();
    const view = space();
    if (!context || !view) return;
    if (panelCovers()) closePanel(false);
    setDrawer(false);
    const existing = view.tabs.find(isCoordinator);
    if (existing) {
      if (existing.id !== view.activeTabId) focusTab(existing.id);
      requestFocus((n) => n + 1);
      return;
    }
    if (opening.has(context.key)) return;
    opening.set(context.key, undefined);
    void commands.workspaceCommand({
      kind: "openTab", spaceId: context.spaceId,
      tab: { kind: "preview", url: coordinatorUrl }, activate: true,
    }).then((id) => {
      if (id == null) opening.delete(context.key);
      else if (opening.has(context.key)) {
        opening.set(context.key, id);
        // Also recover if a disconnected client missed both open and close.
        setTimeout(() => {
          if (opening.get(context.key) === id) opening.delete(context.key);
        }, 5000);
      }
    }).catch((error) => {
      opening.delete(context.key);
      reportError(error);
    });
  }
  function lastTerminalPane() {
    const view = space();
    for (const id of view?.tabMru ?? []) {
      const tab = view?.tabs.find((tab) => tab.id === id);
      if (tab?.kind === "terminal" && !tab.private) return tab.activeLeafId;
    }
  }
  return { openChat, focusRequest, lastTerminalPane };
}
