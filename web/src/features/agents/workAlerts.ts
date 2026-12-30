import { commands, type WorkFocus, type WorkNotice } from "@/core/commands";
import { osNotify } from "@/features/agents/lib/notify";
import { toast } from "@/ui/toast";

/** Only identity crosses the focus boundary. */
export type WorkDecisionFocus = Pick<
  WorkNotice,
  "spaceId" | "activationEpoch" | "revision"
> & {
  task: number;
  questionRevision?: number | null;
};
export type WorkView = WorkFocus & { decisions?: WorkDecisionFocus[] };

function onScreen(row: WorkNotice, view?: WorkView) {
  if (!view || row.leafId != null) return false;
  if (row.task == null) return view.chat && row.spaceId === view.spaceId;
  if (row.group === "new") return view.tasks && row.spaceId === view.spaceId;
  return (
    view.decisions?.some(
      (item) =>
        item.spaceId === row.spaceId &&
        item.activationEpoch === row.activationEpoch &&
        item.task === row.task &&
        item.revision === row.revision &&
        (item.questionRevision ?? undefined) === row.question?.revision,
    ) === true
  );
}

/**
 * A paired page gets no alert from the host, so it tells what is new in the
 * bell itself: never what it shows already, and nothing of before it opened.
 * Only a decision or a blocker interrupts. A result waits in the bell and on its task.
 */
export function createWorkAlerts(
  open: (row: WorkNotice) => void,
  sound: () => boolean,
) {
  // A replacement question can arrive in the same millisecond under the same id.
  const version = (row: WorkNotice) =>
    `${row.activationEpoch}:${row.at}:${row.question?.revision ?? ""}`;
  let told: Map<string, string> | undefined;
  return (
    rows: readonly WorkNotice[],
    view: WorkView | undefined,
    enabled = true,
  ) => {
    const before = told;
    const current = new Map(rows.map((row) => [row.id, version(row)]));
    told = current;
    // A peer may have answered or replaced a question while its toast was up.
    for (const [id, previous] of before ?? [])
      if (!enabled || current.get(id) !== previous) toast.dismiss(id);
    if (!enabled) return;
    const focused = document.hasFocus() && !document.hidden;
    for (const row of rows) {
      if (!focused || !onScreen(row, view)) continue;
      if (row.group === "needs") toast.dismiss(row.id);
      if (row.group === "new" && row.kind !== "attention")
        void commands
          .agentAcknowledge({ kind: "dismiss", id: row.id })
          .catch(console.error);
    }
    if (!before) return;
    const news = rows.filter(
      (row) =>
        row.group === "needs" &&
        !row.read &&
        before.get(row.id) !== version(row) &&
        (!focused || !onScreen(row, view)),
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
        .then((module) => {
          if (sound() && told?.get(row.id) === version(row))
            module.playAgentNotificationSound();
        })
        .catch(() => {});
  };
}
