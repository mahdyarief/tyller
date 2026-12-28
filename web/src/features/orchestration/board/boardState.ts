import { statusLabel } from "../TaskStatus";
import type { Attention, BoardReply, BoardSpace, BoardTask } from "./boardRequests";

export const COLUMNS = [
  { id: "backlog", label: "Backlog", empty: "Nothing planned." },
  { id: "working", label: "Working", empty: "Nobody is working." },
  { id: "needs_you", label: "Needs you", empty: "Nothing needs you." },
  { id: "done", label: "Done", empty: "Nothing finished yet." },
] as const;

export type ColumnId = (typeof COLUMNS)[number]["id"];

/** What one Space contributes. `reply` stays while a later read fails. */
export type SpaceBoard = {
  space: BoardSpace;
  reply?: BoardReply;
  problem?: "denied" | "failed";
  /** Reads the Space again, joined with a change that arrives meanwhile. */
  refresh: () => void;
  /** Shows the reply of an added task at once. */
  adopt: (reply: BoardReply) => void;
};

export type BoardCard = { key: string; space: BoardSpace; task: BoardTask };

export function columnOf(task: BoardTask): ColumnId {
  if (task.status === "done" || task.status === "canceled") return "done";
  if (task.attention) return "needs_you";
  return task.status === "planned" ? "backlog" : "working";
}

/** The words the Tasks page uses for the same states. */
const ATTENTION: Record<Attention, string> = {
  approval: "Waiting for approval",
  question: "Question",
  stop: "Stop requested",
  brief: "Waiting for input",
  asked: "Needs you",
  review: "Needs check",
  failed: "Failed",
  stopped: "Stopped",
  waiting: "Waiting",
  quiet: "Needs check",
};

export function cardLabel(task: BoardTask) {
  if (columnOf(task) === "needs_you" && task.attention)
    return ATTENTION[task.attention] ?? statusLabel("needs_you");
  return task.status === "in_progress" ? "Running" : statusLabel(task.status);
}

const changed = ({ task }: BoardCard) => task.updatedAt ?? task.createdAt ?? 0;

/** Same place for equal cards on every read: by Space, then by task. */
const byPlace = (a: BoardCard, b: BoardCard) =>
  a.space.name.localeCompare(b.space.name) ||
  a.space.spaceId.localeCompare(b.space.spaceId) ||
  a.task.id - b.task.id;

/** Every task once. Task numbers belong to a Space, so the key holds both. */
export function projectBoard(boards: readonly SpaceBoard[]) {
  const columns: Record<ColumnId, BoardCard[]> = {
    backlog: [],
    working: [],
    needs_you: [],
    done: [],
  };
  for (const { space, reply } of boards)
    for (const task of reply?.tasks ?? [])
      columns[columnOf(task)].push({
        key: `${space.key}:${task.id}`,
        space,
        task,
      });
  columns.backlog.sort(byPlace);
  columns.working.sort(byPlace);
  columns.needs_you.sort((a, b) => changed(a) - changed(b) || byPlace(a, b));
  columns.done.sort((a, b) => changed(b) - changed(a) || byPlace(a, b));
  return columns;
}

/** The chosen Space, or all of them when it is gone or none was chosen. */
export function shownSpaces(spaces: readonly BoardSpace[], filter?: string) {
  const chosen = spaces.filter((space) => space.spaceId === filter);
  return chosen.length ? chosen : spaces;
}
