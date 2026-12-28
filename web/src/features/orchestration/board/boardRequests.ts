import { errorMessage } from "@/core/errorMessage";
import type { TaskItem } from "../WorkerPanel";

/** One activation of one Space. `key` changes with the Space, its activation and the Tyller run. */
export type BoardSpace = {
  key: string;
  name: string;
  spaceId: string;
  bootId: string;
  activationEpoch: number;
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

export type BoardTask = TaskItem & { attention?: Attention; agent?: BoardAgent };

export type BoardReply = {
  enabled: boolean;
  activationEpoch: number;
  canAdd: boolean;
  canSetStatus: boolean;
  tasks: BoardTask[];
};

export type NewTask = { requestId: string; title: string; note?: string };

export type BoardSend = <T>(
  request: Pick<BoardSpace, "spaceId" | "bootId" | "activationEpoch"> &
    ({ kind: "board" } | ({ kind: "addTask" } & NewTask)),
) => Promise<T>;

const MAX_READS = 4;

/** The two board actions. At most four Spaces are read at once. */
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
