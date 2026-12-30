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
  /** Its folder on this host, for what GitHub knows about it. */
  folder?: string;
};

/** What the host says about an open task: what the person decides, or what became of its worker. */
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
  | "quiet";

/** The agent of the task's latest run. */
export type BoardAgent = {
  /** Its tab. */
  name: string;
  provider: string;
  /** The name of the added account it runs with. */
  account?: string;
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
  /** All active assignments on this task. Older hosts only describe the latest. */
  activeRuns?: number;
  /** A task of the same Space, which may be gone. */
  parentTask?: number;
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
  /** When the first automatic cleanup removes old finished tasks. */
  cleanupAt?: number | null;
  /** Grows when finished tasks were removed. */
  cleaned?: number;
  /** The last change is not on disk yet. */
  unsaved?: true;
  coordinator?: BoardCoordinator;
};

/** A task as an export has it. Times are in milliseconds. */
export type TransferTask = {
  id: number;
  title: string;
  note: string;
  status: string;
  createdAt: number;
  updatedAt: number;
  /** An older host sends none. */
  links?: string[];
};
export type ImportRow = { title: string; note: string };
/** What an import adds, or would add. `invalid` counts the rows from 0. */
export type ImportReply = {
  count: number;
  duplicates: number;
  invalid: { index: number; field: "title" | "note" }[];
  /** How many open tasks still fit. */
  room: number;
};

/** Whether old finished tasks go automatically, and from when if not yet. */
export type AutoCleanup = { auto: boolean; autoFrom?: number };
/** What a cleanup would remove; `until` and `digest` name exactly that. */
export type CleanupPreview = AutoCleanup & { count: number; until: number; digest: string };

export type NewTask = { requestId: string; title: string; note?: string };

export type BoardSend = <T>(
  request: Pick<BoardSpace, "spaceId" | "bootId" | "activationEpoch"> &
    (
      | { kind: "board" }
      | { kind: "closedTasks"; before?: number }
      | { kind: "exportTasks"; before?: number; closedUntil?: number }
      | { kind: "previewCleanup"; age: number }
      | { kind: "applyCleanup"; until: number; digest: string }
      | { kind: "setCleanup"; on: boolean }
      | { kind: "importTasks"; rows: ImportRow[]; apply: boolean }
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
    /** Every task of a Space, or of one cleanup, lowest number first. */
    async everyTask(space: BoardSpace, closedUntil?: number) {
      const tasks: TransferTask[] = [];
      let before: number | undefined;
      do {
        const page = await send<{ tasks: TransferTask[]; next?: number }>({
          ...scope(space),
          kind: "exportTasks",
          before,
          closedUntil,
        });
        tasks.push(...page.tasks);
        before = page.next;
      } while (before !== undefined);
      return tasks.reverse();
    },
    /** Tasks finished at least `age` days ago. */
    previewCleanup: (space: BoardSpace, age: number) =>
      send<CleanupPreview>({ ...scope(space), kind: "previewCleanup", age }),
    applyCleanup: (space: BoardSpace, { until, digest }: CleanupPreview) =>
      send<{ removed: number }>({ ...scope(space), kind: "applyCleanup", until, digest }),
    setCleanup: (space: BoardSpace, on: boolean) =>
      send<AutoCleanup>({ ...scope(space), kind: "setCleanup", on }),
    /** Without `apply` it only says what would happen. */
    importTasks: (space: BoardSpace, rows: ImportRow[], apply: boolean) =>
      send<ImportReply>({ ...scope(space), kind: "importTasks", rows, apply }),
    add: (space: BoardSpace, task: NewTask) =>
      send<BoardReply & { added: number }>({
        ...scope(space),
        kind: "addTask",
        ...task,
      }),
  };
}

export type BoardRequests = ReturnType<typeof createBoardRequests>;

/** This device or window may not see the Space: no retry would help. */
export const isDenied = (error: unknown) =>
  /\b(not granted|View permission is missing|wrong workspace window|unknown space|permission denied)\b/.test(
    errorMessage(error),
  );
