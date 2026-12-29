import { commands, type WorkFocus, type WorkNotice } from "@/core/commands";
import { osNotify } from "@/features/agents/lib/notify";
import { toast } from "@/ui/toast";

/**
 * A paired page gets no alert from the host, so it tells what is new in the
 * bell itself: never what it shows already, and nothing of before it opened.
 * Only a decision or a blocker interrupts. A result waits in the bell and on its task.
 */
export function createWorkAlerts(
  open: (row: WorkNotice) => void,
  sound: () => boolean,
) {
  let told: Map<string, number> | undefined;
  return (rows: readonly WorkNotice[], view: WorkFocus | undefined) => {
    const before = told;
    told = new Map(rows.map((row) => [row.id, row.at]));
    const focused = document.hasFocus() && !document.hidden;
    const onScreen = (row: WorkNotice) =>
      focused &&
      view?.spaceId === row.spaceId &&
      (row.task == null ? view.chat : view.tasks);
    for (const row of rows)
      if (onScreen(row) && row.kind !== "attention")
        void commands
          .agentAcknowledge({ kind: "dismiss", id: row.id })
          .catch(console.error);
    if (!before) return;
    const news = rows.filter(
      (row) =>
        row.group === "needs" && !row.read && before.get(row.id) !== row.at && !onScreen(row),
    );
    const row = news[0];
    if (!row) return;
    const title = `${row.label} · ${row.spaceName}`;
    const more = news.length > 1 ? ` · and ${news.length - 1} more` : "";
    if (focused)
      toast(title, {
        id: row.id,
        description: row.title + more,
        action: { label: "Open", onClick: () => open(row) },
        duration: 6000,
      });
    // Asking for the permission here would only be refused: Settings does it.
    else if (globalThis.Notification?.permission === "granted")
      void osNotify(title, row.title + more);
    else return;
    if (sound())
      void import("@/features/agents/lib/sound")
        .then((module) => module.playAgentNotificationSound())
        .catch(() => {});
  };
}
