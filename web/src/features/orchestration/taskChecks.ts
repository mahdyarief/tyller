import type {
  ChatAction,
  ChatReply_Serialize,
  PullRead_Serialize as PullRead,
  PullStatus,
  WaitStatus_Serialize as WaitStatus,
  WakeStatus_Serialize,
} from "@/core/bindings";
import { nameOf } from "@/features/github/lib/links";
import { stateName } from "@/features/github/lib/words";
import { readLink } from "./taskLinks";

export type { WaitStatus };
export type Checks = Pick<
  WakeStatus_Serialize,
  "pulls" | "canWait" | "waits" | "canReadPull" | "pullRepo" | "pullReads"
>;
export type ChecksRequest = (
  action: ChatAction,
) => Promise<ChatReply_Serialize>;
export async function sendCheck(request: ChecksRequest, action: ChatAction) {
  const reply = await request(action);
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
      // The host stores one observation per PR. Reuse it after an alias
      // disappears only when the saved repository is still the local one.
      const reads = wake?.pullReads;
      const read =
        reads?.find(matches) ??
        (local
          ? reads?.find(
              (item) =>
                item.task === task.id &&
                item.number === number &&
                repository(item.repo) === here,
            )
          : undefined);
      const result = read
        ? seen.find(
            (item) =>
              item.task === task.id &&
              item.number === number &&
              item.link === read.link,
          )
        : seen.find(matches);
      const mismatch = read?.repo && repository(read.repo) !== repo;
      const key = JSON.stringify([repo, number]);
      const row: PullRow = { task, link, number, repo, local, foreign };
      if (!foreign && !mismatch) {
        row.read = read;
        if (
          !read ||
          (read.lastSuccess === result?.at && (read.repo || ref.repo))
        )
          row.seen = result;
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
