import { type AgentEntity_Serialize, type Tab_Serialize } from "@/core/commands";
import { displayAgent } from "@/features/agents";
import { sessionStatus } from "@/features/agents/monitor/activity";
import { StatusIcon } from "@/features/orchestration/TaskStatus";
import type { TaskStatus } from "@/features/orchestration/WorkerPanel";
import { tabLabel } from "@/features/tabs/tabPresentation";
import { Icon } from "@/ui/Icon";
import type { RemoteTab } from "@/web/tabs";
import { CancelCircleIcon, CircleIcon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";

export type Row = {
  tabId: number;
  leafId?: number;
  title: string;
  name: string;
  status: string;
  /** When its last output came, while it is quiet. */
  quietSince?: number;
  updatedAt?: number;
  /** A worker's last change in the worker list, the same on desktop and /app. */
  changedAt?: number;
  /** The agent's id while none of its hooks reported: only that it runs is known. */
  silent?: string;
  /** The live coordinator's worker, drawn indented under it. */
  child?: boolean;
  /** It asked through `tyller task report`; its hooks only say that its turn ended. */
  asks?: boolean;
  /** It has done its task and waits for the next one. */
  free?: boolean;
  role?: "coordinator" | "worker";
};

export type WorkersBoard = {
  coordinator?: {
    tabId?: number;
    name?: string;
    state?: string;
    provider?: string;
  };
  children: readonly {
    tabId?: number;
    tabName?: string;
    title?: string;
    provider?: string;
    status?: string;
    updatedAt?: number;
  }[];
};

/** Coordinator first, then its workers indented, then every other agent once. */
export function arrangeWorkspaceAgents(
  rows: readonly Row[],
  workers?: WorkersBoard,
): Row[] {
  if (!workers?.coordinator) return [...rows];
  const byTab = new Map(rows.map((row) => [row.tabId, row]));
  const used = new Set<number>();
  const out: Row[] = [];
  const coordinator = workers.coordinator;
  if (coordinator.tabId != null) {
    const existing = byTab.get(coordinator.tabId);
    out.push(
      existing
        ? { ...existing, role: "coordinator" }
        : {
            tabId: coordinator.tabId,
            title: coordinator.name?.trim() || "coordinator",
            name: displayAgent(coordinator.provider ?? ""),
            status: coordinator.state === "running" ? "running" : "ended",
            role: "coordinator",
          },
    );
    used.add(coordinator.tabId);
  }
  for (const child of workers.children) {
    if (child.tabId == null || used.has(child.tabId)) continue;
    const existing = byTab.get(child.tabId);
    out.push(
      existing
        ? {
            ...existing,
            title: child.title?.trim() || existing.title,
            changedAt: child.updatedAt,
            child: true,
            asks: child.status === "question",
            free: child.status === "free",
            role: "worker",
          }
        : {
            tabId: child.tabId,
            title: child.title?.trim() || child.tabName?.trim() || "worker",
            name: displayAgent(child.provider ?? ""),
            status: child.status ?? "running",
            changedAt: child.updatedAt,
            child: true,
            role: "worker",
          },
    );
    used.add(child.tabId);
  }
  for (const row of rows) if (!used.has(row.tabId)) out.push(row);
  return out;
}

export type Hooks = "off" | "on" | "enabling" | "enabled" | { error: string };

/** The short age at the end of a row. */
export function formatAge(updatedAt: number, now: number): string {
  const minutes = Math.floor((now - updatedAt) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${hours}h` : `${Math.floor(hours / 24)}d`;
}

export const clockTime = (at: number) =>
  new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** The Tasks panel's icon for a state in words; the others are drawn here. */
const TASK_ICON: Record<string, TaskStatus> = {
  Starting: "planned",
  Running: "in_progress",
  "In review": "waiting",
  "Needs you": "needs_you",
  Reported: "done",
  Done: "done",
  Ended: "canceled",
};

export function StateMark(props: { state: string }) {
  return (
    <span
      data-state={props.state}
      class={[
        "inline-flex shrink-0 [&_svg]:size-3.5",
        props.state === "Running" && "animate-spin motion-reduce:animate-none",
      ]}
    >
      <Show
        when={TASK_ICON[props.state]}
        fallback={
          <Icon
            icon={props.state === "Failed" ? CancelCircleIcon : CircleIcon}
            size={16}
            strokeWidth={1.5}
            class={
              props.state === "Failed" ? "text-destructive" : "text-koma-dim"
            }
          />
        }
      >
        {(status) => <StatusIcon status={status()} />}
      </Show>
    </span>
  );
}

export const rowKey = (row: { tabId: number; leafId?: number }) =>
  `${row.tabId}:${row.leafId ?? ""}`;

/** What tells rows with the same title apart: the agent, then a number. */
export function lookalikes(rows: readonly Row[]): Map<string, string> {
  const out = new Map<string, string>();
  for (const row of rows) {
    const same = rows.filter((other) => other.title === row.title);
    if (same.length < 2) continue;
    const twins = same.filter((other) => other.name === row.name);
    out.set(
      rowKey(row),
      twins.length > 1 ? `${row.name} ${twins.indexOf(row) + 1}` : row.name,
    );
  }
  return out;
}

export function workspaceAgents(
  spaceId: string,
  tabs: readonly Tab_Serialize[],
  entities: Record<string, AgentEntity_Serialize> | undefined,
  remoteTabs: readonly RemoteTab[] | undefined,
): Row[] {
  const titles = new Map(
    tabs
      .filter((t) => t.kind === "terminal" && !t.private)
      .map((t) => [t.id, tabLabel(t)]),
  );
  const rows: Row[] = [];
  // Shortcut: keyed by tab+active leaf; remote tabs that expose no pane cannot
  // be matched to a leaf and stay as their own row.
  const seen = new Set<string>();
  for (const { tabId, leafId, session, managed, activity } of Object.values(
    entities ?? {},
  )) {
    if (tabId == null || leafId == null || (!session && !managed && !activity))
      continue;
    const title = titles.get(tabId);
    if (title === undefined) continue;
    const status = managed?.pendingReview
      ? "needs-review"
      : (managed?.phase ?? (session ? sessionStatus(session) : activity));
    if (!status) continue;
    const key = `${tabId}:${leafId}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const updatedAt = session?.updatedAt ?? session?.stateSince;
    const row: Row = {
      tabId,
      leafId,
      title,
      name: displayAgent(session?.agent ?? ""),
      status,
    };
    if (session && status === "quiet" && session.quietSince)
      row.quietSince = session.quietSince;
    if (session && session.provenance !== "hook") row.silent = session.agent;
    if (typeof updatedAt === "number" && updatedAt > 0)
      row.updatedAt = updatedAt;
    rows.push(row);
  }
  for (const tab of remoteTabs ?? []) {
    const title = titles.get(tab.id);
    if (
      tab.spaceId !== spaceId ||
      tab.kind !== "terminal" ||
      !tab.agent ||
      title === undefined
    )
      continue;
    const leafId = tab.agent.pane;
    const key = leafId == null ? null : `${tab.id}:${leafId}`;
    if (key !== null && seen.has(key)) continue;
    const row: Row = {
      tabId: tab.id,
      title,
      name: displayAgent(tab.agent.kind ?? ""),
      status:
        tab.agent.silent && tab.agent.state === "idle"
          ? "running"
          : tab.agent.state,
    };
    if (tab.agent.silent && tab.agent.kind) row.silent = tab.agent.kind;
    if (tab.agent.quietSince) row.quietSince = tab.agent.quietSince;
    if (leafId != null) {
      row.leafId = leafId;
      seen.add(`${tab.id}:${leafId}`);
    }
    rows.push(row);
  }
  return rows;
}
