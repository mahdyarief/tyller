import type { BoardReply, BoardSpace, BoardTask } from "../boardRequests";

export const space = (id: string, name: string, epoch = 1): BoardSpace => ({
  key: JSON.stringify(["boot", id, epoch]),
  name,
  spaceId: id,
  bootId: "boot",
  activationEpoch: epoch,
});

export const task = (
  id: number,
  title: string,
  more: Partial<BoardTask> = {},
): BoardTask => ({ id, title, status: "planned", revision: 1, ...more });

let generation = 0;
/** Each reply is newer than the one made before it. */
export const boardReply = (
  tasks: BoardTask[],
  more: Partial<BoardReply> = {},
): BoardReply => ({
  enabled: true,
  activationEpoch: 1,
  canAdd: true,
  canSetStatus: true,
  generation: ++generation,
  tasks,
  ...more,
});
