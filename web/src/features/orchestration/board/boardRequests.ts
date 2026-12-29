import { errorMessage } from "@/core/errorMessage";
import type { TaskItem } from "../WorkerPanel";

/** One activation of one Space. `key` changes with the Space, its activation and the Tyller run. */
export type BoardSpace = {
  key: string;
  name: string;
  spaceId: string;
  bootId: string;
  activationEpoch: number;
  /** The label of the other desktop window that shows it: read-only here. */
  window?: string;
};

/** Why a task needs the person; the host decides it. */
export type Attention =
  | "approval"
  | "question"
  | "stop"
  | "brief"
  | "asked"
  | "review"
  | "failed"
  | "stopped"
  | "exited"
  | "waiting"
  | "quiet";

/** The agent of the task's latest run. */
export type BoardAgent = {
  /** Its tab. */
  name: string;
  provider: string;
  model?: string;
  role?: string;
  /** The coordinator directs it. */
  coordinator?: true;
};

/** The task's latest run. Times are in milliseconds. */
export type BoardRun = {
  active: boolean;
  startedAt: number;
  endedAt?: number;
  reportedAt?: number;
  /** One line of the last report. */
  progress?: string;
  quietSince?: number;
};

export type BoardTask = TaskItem & {
  attention?: Attention;
  /** The open question, proposals or stop requests; an older host sends none. */
  evidence?: string;
  agent?: BoardAgent;
  run?: BoardRun;
  /** A task of the same Space, which may be gone. */
  parentTask?: number;
  branch?: string;
};

export type BoardCoordinator = {
  /** Only about the chat. */
  state: "idle" | "queued" | "working" | "waiting" | "failed";
  since?: number;
  queued?: number;
  /** A Coordinator also runs in this terminal tab. */
  terminal?: { name: string; provider?: string };
};

export type BoardReply = {
  enabled: boolean;
  activationEpoch: number;
  canAdd: boolean;
  canSetStatus: boolean;
  tasks: BoardTask[];
  /** Grows with every reply of one Tyller run. */
  generation: number;
  window?: string;
  /** Older closed tasks are not in `tasks`. */
  closedMore?: boolean;
  /** The last change is not on disk yet. */
  unsaved?: true;
  coordinator?: BoardCoordinator;
};

export type NewTask = { requestId: string; title: string; note?: string };

export type BoardSend = <T>(
  request: Pick<BoardSpace, "spaceId" | "bootId" | "activationEpoch"> &
    (
      | { kind: "board" }
      | { kind: "closedTasks"; before?: number }
      | ({ kind: "addTask" } & NewTask)
    ),
) => Promise<T>;

const MAX_READS = 4;

/** The board actions. At most four Spaces are read at once. */
export function createBoardRequests(send: BoardSend) {
  let reads = 0;
  const waiting: (() => void)[] = [];
  const scope = ({ spaceId, bootId, activationEpoch }: BoardSpace) => ({
    spaceId,
    bootId,
    activationEpoch,
  });
  return {
    async read(space: BoardSpace) {
      if (reads >= MAX_READS)
        await new Promise<void>((resolve) => waiting.push(resolve));
      else reads++;
      try {
        return await send<BoardReply>({ ...scope(space), kind: "board" });
      } finally {
        // The place goes straight to the next one, so the count stays.
        const next = waiting.shift();
        if (next) next();
        else reads--;
      }
    },
    older: (space: BoardSpace, before?: number) =>
      send<{ closed?: BoardTask[]; closedNext?: number }>({
        ...scope(space),
        kind: "closedTasks",
        before,
      }),
    add: (space: BoardSpace, task: NewTask) =>
      send<BoardReply & { added: number }>({
        ...scope(space),
        kind: "addTask",
        ...task,
      }),
  };
}

/** This device or window may not see the Space: no retry would help. */
export const isDenied = (error: unknown) =>
  /\b(not granted|View permission is missing|wrong workspace window|unknown space|permission denied)\b/.test(
    errorMessage(error),
  );
