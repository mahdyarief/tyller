import { createSignal, onCleanup } from "solid-js";
import { createOlderTasks } from "../olderTasks";
import type { BoardSpace, createBoardRequests } from "./boardRequests";
import type { SpaceBoard } from "./boardState";

type Older = ReturnType<typeof createOlderTasks>;

/** The older closed tasks of every Space on the board, read when asked. */
export function createBoardOlder(
  boards: () => Record<string, SpaceBoard | undefined>,
  read: ReturnType<typeof createBoardRequests>["older"],
) {
  const [held, setHeld] = createSignal<Record<string, Older>>({}, { ownedWrite: true });
  return {
    /** Holds them until its owner is disposed. */
    follow(space: BoardSpace) {
      const older = createOlderTasks({
        list: () => boards()[space.key]?.reply,
        read: (before) => read(space, before),
      });
      setHeld((all) => ({ ...all, [space.key]: older }));
      onCleanup(() => setHeld(({ [space.key]: _, ...others }) => others));
    },
    /** The board with the older tasks read so far; its own rows count. */
    withOlder<B extends Pick<SpaceBoard, "space" | "reply">>(board: B): B {
      const older = held()[board.space.key]?.older() ?? [];
      if (!board.reply || !older.length) return board;
      const ids = new Set(board.reply.tasks.map((task) => task.id));
      const tasks = [...board.reply.tasks, ...older.filter((task) => !ids.has(task.id))];
      return { ...board, reply: { ...board.reply, tasks } };
    },
    /** Of the shown Spaces: nothing when all their closed tasks are there. */
    more(shown: readonly Pick<SpaceBoard, "space">[]) {
      const left = shown.flatMap(({ space }) => {
        const older = held()[space.key];
        return older?.hasOlder() ? [older] : [];
      });
      if (!left.length) return;
      return {
        loading: left.some((older) => older.loadingOlder()),
        error: left.map((older) => older.olderError()).find(Boolean),
        load: () => {
          for (const older of left) void older.loadOlder();
        },
      };
    },
  };
}

export type OlderCards = NonNullable<ReturnType<ReturnType<typeof createBoardOlder>["more"]>>;
