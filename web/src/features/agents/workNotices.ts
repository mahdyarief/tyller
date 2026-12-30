import type { WorkNotice } from "@/core/commands";

/** A restored row can still open its task while waiting for live choices. */
export function questionRevision(row: WorkNotice) {
  return row.question?.revision ?? row.restoredQuestionRevision ?? undefined;
}

// Replacing a reused slot also retires the button under a held pointer.
export function workKey(row: WorkNotice) {
  return JSON.stringify([
    row.id,
    row.activationEpoch,
    row.chatId,
    row.task,
    row.revision,
    row.kind,
    row.leafId,
    row.at,
    questionRevision(row),
  ]);
}

/** What the bell needs from the app around it; set once by the window. */
export const workNotices: {
  /** Shows the Space of a row, with its task or the Coordinator chat. */
  open?: (row: WorkNotice) => void;
  /** The name of the Space that holds a terminal tab. */
  spaceOf?: (tabId: number) => string | undefined;
} = {};
