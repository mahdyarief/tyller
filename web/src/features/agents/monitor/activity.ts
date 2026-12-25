// The one state a person sees for an agent, from real agent entity snapshots.
export type ActivityRow = {
  tabId: number;
  leafId?: number;
  title: string;
  name: string;
  status: string;
  updatedAt?: number;
  silent?: string;
};

export type LeafActivity = {
  tabId: number;
  /** Latest accepted status. */
  raw: string;
  updatedAt?: number;
};

export type ActivityState = {
  spaceId: string;
  leaves: Record<string, LeafActivity>;
};

export type TabGroup = {
  tabId: number;
  title: string;
  leaves: { row: ActivityRow; activity?: LeafActivity }[];
};

/** A status in plain words; anything else only proves that the agent runs. */
export function stateText(status: string): string {
  switch (status) {
    case "starting":
      return "Starting";
    case "quiet":
      return "Quiet";
    case "idle":
      return "Idle";
    case "needs-input":
    case "needs-approval":
    case "needs-review":
    case "attention":
    case "question":
    case "waiting_paste":
      return "Needs you";
    case "reviewing":
      return "In review";
    case "free":
      return "Free";
    case "reported":
      return "Reported";
    case "done":
    case "finished":
    case "complete":
      return "Done";
    case "error":
    case "failed":
      return "Failed";
    case "exited":
    case "ended":
      return "Ended";
    default:
      return "Running";
  }
}

/**
 * What to call a session. An agent without hooks stays `starting`: all that is
 * known is that it runs, and for Freebuff whether it still prints.
 */
export function sessionStatus(session: {
  state: string;
  quietSince?: number | null;
}): string {
  if (session.state !== "starting") return session.state;
  return session.quietSince != null ? "quiet" : "running";
}

/**
 * Fold one snapshot into the tracked state. A timestamp no newer than the one
 * already seen is a stale replay and keeps the previous entry. Leaves missing
 * from `rows` stay while their tab is in `liveTabs` and drop otherwise, so a
 * closed tab, workspace switch or dropped remote snapshot clears them.
 */
export function foldActivity(
  prev: ActivityState | undefined,
  spaceId: string,
  rows: readonly ActivityRow[],
  liveTabs: ReadonlySet<number>,
): ActivityState {
  const base = prev && prev.spaceId === spaceId ? prev.leaves : {};
  const leaves: Record<string, LeafActivity> = {};
  for (const [key, leaf] of Object.entries(base))
    if (liveTabs.has(leaf.tabId)) leaves[key] = leaf;
  for (const row of rows) {
    if (row.leafId == null) continue;
    const key = `${row.tabId}:${row.leafId}`;
    const old = base[key];
    const stale =
      old?.updatedAt != null &&
      row.updatedAt != null &&
      row.updatedAt <= old.updatedAt;
    leaves[key] = stale
      ? old
      : {
          tabId: row.tabId,
          raw: row.status,
          updatedAt: row.updatedAt ?? old?.updatedAt,
        };
  }
  return { spaceId, leaves };
}

export function groupByTab(
  rows: readonly ActivityRow[],
  state: ActivityState | undefined,
): TabGroup[] {
  const groups = new Map<number, TabGroup>();
  for (const row of rows) {
    let group = groups.get(row.tabId);
    if (!group) {
      group = { tabId: row.tabId, title: row.title, leaves: [] };
      groups.set(row.tabId, group);
    }
    const activity =
      row.leafId == null ? undefined : state?.leaves[`${row.tabId}:${row.leafId}`];
    group.leaves.push(activity ? { row, activity } : { row });
  }
  return [...groups.values()];
}
