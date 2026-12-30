import type {
  ChatAction,
  ChatReply_Serialize,
  PullStatus,
  WakeStatus_Serialize,
} from "@/core/bindings";
import { nameOf } from "@/features/github/lib/links";
import { stateName } from "@/features/github/lib/words";
import { readLink } from "./taskLinks";

// Optional fields keep snapshots from older hosts usable. The only pending
// binding extension is here, at the coordinatorChat boundary.
type Wait = {
  request: string;
  task: number;
  revision: number;
  due: number;
  trigger: "taskChanged" | "pull";
  link?: string | null;
};
export type WaitStatus = Wait & {
  state:
    | "waiting"
    | "retrying"
    | "event"
    | "elapsed"
    | "checked"
    | "failed"
    | "cancelled";
  at?: number | null;
  next?: number | null;
  attempts: number;
};
type PullRead = {
  task: number;
  link: string;
  repo?: string | null;
  number: number;
  attemptedAt: number;
  stale: boolean;
  lastSuccess?: number | null;
};
export type Checks = Pick<WakeStatus_Serialize, "pulls"> & {
  canWait?: boolean | null;
  waits?: readonly WaitStatus[] | null;
  canReadPull?: boolean | null;
  pullRepo?: string | null;
  pullReads?: readonly PullRead[] | null;
};
type WaitAction =
  | ({ kind: "waitTask" } & Wait)
  | ({ kind: "cancelWait" } & Pick<Wait, "task" | "request">);
export type ChecksRequest = (
  action: ChatAction,
) => Promise<ChatReply_Serialize>;
export async function sendCheck(
  request: ChecksRequest,
  action: ChatAction | WaitAction,
) {
  const reply = await request(action as ChatAction);
  if (reply.kind !== "changed") throw Error("unconfirmed");
}

export type CheckTask = {
  id: number;
  revision: number;
  title?: string;
  status: string;
  links?: string[];
};
export type PullRow = {
  task: CheckTask;
  link: string;
  number: number;
  repo?: string;
  local: boolean;
  foreign: boolean;
  seen?: PullStatus;
  read?: PullRead;
};
export const activeWait = (item: WaitStatus) =>
  item.state === "waiting" || item.state === "retrying";
export const openTask = (task: CheckTask) =>
  task.status !== "done" && task.status !== "canceled";
export const hasChecks = (wake?: Checks | null) =>
  wake?.canWait != null ||
  wake?.canReadPull != null ||
  !!wake?.waits?.length ||
  !!wake?.pullRepo ||
  !!wake?.pullReads?.length;
export function repository(value?: string | null) {
  if (value && /^[a-z0-9.-]+\/[a-z0-9_.-]+\/[a-z0-9_.-]+$/i.test(value))
    return value.toLowerCase();
}
export function canRead(row: PullRow, wake?: Checks | null) {
  if (!hasChecks(wake)) return true; // Original manual read, validated by the host.
  return wake?.canReadPull === true && !row.foreign;
}

/** Match only current links. A bare number belongs to the verified Space repo. */
export function pullRows(
  tasks: readonly CheckTask[],
  seen: readonly PullStatus[],
  wake?: Checks | null,
): PullRow[] {
  const here = repository(wake?.pullRepo);
  const rows: PullRow[] = [];
  for (const task of tasks) {
    const known = new Map<string, PullRow>();
    for (const link of task.links ?? []) {
      const ref = readLink(link);
      const number = ref.number;
      if (
        !number ||
        !Number.isSafeInteger(number) ||
        number < 1 ||
        number > 0xffffffff
      )
        continue;
      const repo = ref.repo ? repository(nameOf(ref.repo)) : here;
      if (ref.repo && !repo) continue;
      const local = !!here && repo === here;
      const foreign = !!here && !!repo && !local;
      const matches = (item: { task: number; link: string; number: number }) =>
        item.task === task.id && item.link === link && item.number === number;
      const read = wake?.pullReads?.find(matches);
      const result = seen.find(matches);
      const mismatch = read?.repo && repository(read.repo) !== repo;
      const key = JSON.stringify([repo, number]);
      const row: PullRow = { task, link, number, repo, local, foreign };
      if (!foreign && !mismatch) {
        row.read = read;
        if (!read || read.lastSuccess === result?.at) row.seen = result;
      }
      const prev = known.get(key);
      if (
        !prev ||
        (row.read?.attemptedAt ?? row.seen?.at ?? 0) >
          (prev.read?.attemptedAt ?? prev.seen?.at ?? 0)
      )
        known.set(key, row);
    }
    for (const row of known.values()) {
      if (
        openTask(task) ||
        row.seen?.state === "open" ||
        row.seen?.state === "draft"
      )
        rows.push(row);
    }
  }
  return rows;
}

export function pullSummary(row: PullRow) {
  const label = `Pull request #${row.number}`;
  if (row.foreign) return `${label} is a reference in another repository.`;
  if (row.read?.stale) return `${label} could not be read. Status out of date.`;
  if (!row.seen) return `${label}: not read yet.`;
  if (row.seen.state === "closed")
    return `${label} was closed without merging.`;
  return `${label}: ${stateName[row.seen.state].toLowerCase()} when last read.`;
}
