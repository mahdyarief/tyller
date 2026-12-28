import { errorMessage } from "@/core/errorMessage";
import { errorText } from "../approveGroup";
import type { NewTask } from "./boardRequests";

/** As the host counts them: characters, not UTF-16 units. */
export const TITLE_MAX = 80;
export const NOTE_MAX = 240;

/** The host refuses control characters, so a line break becomes a space. */
const oneLine = (text: string) => text.replace(/[\s\p{Cc}]+/gu, " ").trim();

export type Draft = { spaceId?: string; title: string; note: string };

export type DraftProblem = { field?: "title" | "note" | "space"; error: string };

/** The cleaned form, or what is wrong with it. */
export function checkDraft(
  draft: Draft,
): { problem: DraftProblem } | { task: Omit<NewTask, "requestId"> } {
  const title = oneLine(draft.title);
  const note = oneLine(draft.note);
  const wrong = (field: DraftProblem["field"], error: string) => ({
    problem: { field, error },
  });
  if (!title) return wrong("title", "Give the task a title.");
  if ([...title].length > TITLE_MAX)
    return wrong("title", `Keep the title to ${TITLE_MAX} characters.`);
  if ([...note].length > NOTE_MAX)
    return wrong("note", `Keep the note to ${NOTE_MAX} characters.`);
  if (!draft.spaceId) return wrong("space", "Choose a Space for the task.");
  return { task: { title, ...(note && { note }) } };
}

/**
 * The same id for the same task until it is stored, so a retry after a lost
 * reply cannot add it twice. Any edit makes it another task.
 */
export function createRequestIds() {
  let held: { content: string; id: string } | undefined;
  return {
    idFor(spaceId: string, task: Omit<NewTask, "requestId">) {
      const content = JSON.stringify([spaceId, task.title, task.note]);
      if (held?.content !== content)
        held = {
          content,
          // `randomUUID` is missing on a page opened over plain http.
          id: Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
            byte.toString(16).padStart(2, "0"),
          ).join(""),
        };
      return held.id;
    },
    stored() {
      held = undefined;
    },
  };
}

export const addErrorText = (error: unknown, space: string) =>
  errorMessage(error).includes("queue_full")
    ? `${space} is full. Close some of its open tasks, then add this one again.`
    : errorText(error);
