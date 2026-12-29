import { reportError } from "@/app/close";
import { commands, type WorkFocus, type WorkNotice } from "@/core/commands";
import { createWorkAlerts } from "@/features/agents/workAlerts";
import { workNotices } from "@/features/agents/workNotices";
import { isCoordinator } from "@/features/orchestration/coordinatorTab";
import { createEffect, createMemo, createSignal } from "solid-js";
import type { AppPlaces } from "./appPlaces";
import type { AppTabs } from "./appTabs";

/** The tasks and the Coordinator chat this window has on screen. */
export function workView(app: AppPlaces): WorkFocus | undefined {
  const spaceId = app.agentsContext()?.spaceId;
  if (!spaceId) return;
  const board = app.board();
  if (board) return { spaceId: board.spaceId ?? spaceId, chat: false, tasks: true };
  const panel = app.panelKind();
  const chat = isCoordinator(app.active() ?? undefined) && !(panel && app.drawerMode());
  return { spaceId, chat, tasks: panel === "agents" };
}

/** Opens a row of the bell in its Space, and tells a paired page what is new. */
export function createAppWorkNotices(app: AppTabs, openChat: () => void) {
  const { agentsContext, meta, space, workspace, remote, summary } = app;
  const [wanted, want] = createSignal<WorkNotice>();
  const open = (row: WorkNotice) => {
    want(row);
    // A Space that never comes up must not open its task much later.
    setTimeout(() => want((now) => (now === row ? undefined : now)), 10_000);
    const { spaceId } = row;
    if (meta()?.id === spaceId) return;
    const target = workspace()?.spaces.find((each) => each.id === spaceId);
    if (remote) app.switchRemoteSpace(spaceId);
    else if (target?.view?.startsWith("space-"))
      void commands.openSpaceWindow(spaceId).catch(reportError);
    else app.act({ kind: "switchSpace", spaceId });
  };
  createEffect(
    () => {
      const row = wanted();
      return row && agentsContext()?.spaceId === row.spaceId && space()
        ? row
        : undefined;
    },
    (row) => {
      if (!row) return;
      // The tabs of the Space before may still be there in this turn.
      setTimeout(() => {
        if (wanted() !== row || !space()) return;
        want(undefined);
        if (row.task == null) openChat();
        else app.openChatTask(row.task);
      });
    },
  );
  workNotices.open = open;
  workNotices.spaceOf = (tabId) => {
    const view = workspace();
    const pane = view?.panes?.find((each) => each.tabId === tabId)?.pane;
    return view?.spaces.find((each) => each.id === pane?.spaceId)?.name;
  };
  if (!remote) return;
  const view = createMemo(() => workView(app));
  const tell = createWorkAlerts(
    open,
    () => app.remotePrefs?.value?.agentNotificationSound !== false,
  );
  createEffect(
    () => summary?.value && { rows: summary.value.work ?? [], view: view() },
    (now) => {
      if (now) tell(now.rows, now.view);
    },
  );
}
