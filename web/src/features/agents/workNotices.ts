import type { WorkNotice } from "@/core/commands";

/** A restored row can still open its task while waiting for live choices. */
export function questionRevision(row: WorkNotice) {
  return row.question?.revision ?? row.restoredQuestionRevision ?? undefined;
}

/** What the bell needs from the app around it; set once by the window. */
export const workNotices: {
  /** Shows the Space of a row, with its task or the Coordinator chat. */
  open?: (row: WorkNotice) => void;
  /** The name of the Space that holds a terminal tab. */
  spaceOf?: (tabId: number) => string | undefined;
} = {};
