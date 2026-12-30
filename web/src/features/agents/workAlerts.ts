import {
  commands,
  type WorkFocus_Deserialize,
  type WorkNotice,
} from "@/core/commands";
import { osNotify } from "@/features/agents/lib/notify";
import { questionRevision } from "@/features/agents/workNotices";
import { toast } from "@/ui/toast";

function onScreen(row: WorkNotice, view?: WorkFocus_Deserialize) {
  if (!view || row.leafId != null) return false;
  if (row.task == null) {
    const chat = view.visibleChat;
    return (
      view.chat &&
      row.spaceId === view.spaceId &&
      (chat
        ? (row.chatId ?? "base") === chat.id &&
          row.activationEpoch === chat.activationEpoch &&
          row.revision <= chat.revision
        : !row.chatId || row.chatId === "base")
    );
  }
  if (row.group === "new") return view.tasks && row.spaceId === view.spaceId;
  return (
    view.decisions?.some(
      (item) =>
        item.spaceId === row.spaceId &&
        item.activationEpoch === row.activationEpoch &&
        item.task === row.task &&
        item.revision === row.revision &&
        (item.questionRevision ?? undefined) === questionRevision(row),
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
    `${row.activationEpoch}:${row.chatId ?? ""}:${row.revision}:${row.at}:${questionRevision(row) ?? ""}`;
  let told: Map<string, string> | undefined;
  const sent = new Map<string, string>();
  return (
    rows: readonly WorkNotice[],
    view: WorkFocus_Deserialize | undefined,
    enabled = true,
  ) => {
    const before = told;
    const current = new Map(rows.map((row) => [row.id, version(row)]));
    told = current;
    for (const [id, value] of sent)
      if (current.get(id) !== value) sent.delete(id);
    // A peer may have answered or replaced a question while its toast was up.
    for (const [id, previous] of before ?? [])
      if (!enabled || current.get(id) !== previous) toast.dismiss(id);
    if (!enabled) return;
    const focused = document.hasFocus() && !document.hidden;
    for (const row of rows) {
      if (!focused || !onScreen(row, view)) continue;
      if (row.group === "needs") toast.dismiss(row.id);
      if (row.group !== "new" || row.kind === "attention") continue;
      const { id, spaceId, activationEpoch, revision, task, chatId } = row;
      const key = version(row);
      if (sent.get(id) === key) continue;
      sent.set(id, key);
      void commands
        .agentAcknowledge({
          kind: "seen-work",
          id,
          spaceId,
          activationEpoch,
          revision,
          task,
          chatId: chatId ?? null,
        })
        .catch((error) => {
          if (sent.get(id) === key) sent.delete(id);
          console.error(error);
        });
    }
    if (!before) return;
    const news = rows.filter(
      (row) =>
        row.group === "needs" &&
        row.restoredQuestionRevision == null &&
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
