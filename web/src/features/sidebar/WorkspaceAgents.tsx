import {
  type AgentEntity_Serialize,
  commands,
  type Tab_Serialize,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { AGENT_LAUNCHERS, displayAgent } from "@/features/agents";
import {
  type ActivityState,
  foldActivity,
  groupByTab,
  sessionStatus,
  stateText,
} from "@/features/agents/monitor/activity";
import { AgentMark } from "@/features/header/AgentMark";
import { StatusIcon } from "@/features/orchestration/TaskStatus";
import type { TaskStatus } from "@/features/orchestration/WorkerPanel";
import { tabLabel } from "@/features/tabs/tabPresentation";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { Popover } from "@/ui/Popover";
import type { RemoteTab } from "@/web/tabs";
import {
  CancelCircleIcon,
  CircleIcon,
  HierarchyIcon,
  InformationCircleIcon,
  MoreHorizontalIcon,
} from "@hugeicons/core-free-icons";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";

type Row = {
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

type Hooks = "off" | "on" | "enabling" | "enabled" | { error: string };

/** The short age at the end of a row. */
export function formatAge(updatedAt: number, now: number): string {
  const minutes = Math.floor((now - updatedAt) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${hours}h` : `${Math.floor(hours / 24)}d`;
}

const clockTime = (at: number) =>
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

function StateMark(props: { state: string }) {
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

const rowKey = (row: { tabId: number; leafId?: number }) =>
  `${row.tabId}:${row.leafId ?? ""}`;

/** What tells rows with the same title apart: the agent, then a number. */
function lookalikes(rows: readonly Row[]): Map<string, string> {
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

export default function WorkspaceAgents(props: {
  spaceId: string;
  name: string;
  tabs: readonly Tab_Serialize[];
  entities?: Record<string, AgentEntity_Serialize>;
  remoteTabs?: readonly RemoteTab[];
  activeTab?: number | null;
  open(tabId: number, leafId?: number): void;
  /** The space's shells run on the host, whose agent settings hooks change. */
  local?: boolean;
  launch?(): void;
  workers?: WorkersBoard;
  adopt?: (tabId: number, pane: number) => void | Promise<void>;
}) {
  const rawRows = createMemo(() =>
    workspaceAgents(
      props.spaceId,
      props.tabs,
      props.entities,
      props.remoteTabs,
    ),
  );
  const rows = createMemo(() =>
    arrangeWorkspaceAgents(rawRows(), props.workers),
  );
  const [adoptError, setAdoptError] = createSignal("");
  const canAdopt = (row: Row) =>
    !!props.local &&
    !!props.adopt &&
    row.leafId != null &&
    !row.child &&
    row.role !== "coordinator" &&
    props.workers?.coordinator?.state !== "running";
  async function adopt(tabId: number, pane: number) {
    setAdoptError("");
    try {
      await props.adopt?.(tabId, pane);
    } catch (error) {
      setAdoptError(errorMessage(error));
    }
  }
  const [activity, setActivity] = createSignal<ActivityState>();
  createEffect(
    () => ({
      spaceId: props.spaceId,
      rows: rows(),
      liveTabs: new Set(
        props.tabs
          .filter((t) => t.kind === "terminal" && !t.private)
          .map((t) => t.id),
      ),
    }),
    (snapshot) => {
      setActivity((prev) =>
        foldActivity(prev, snapshot.spaceId, snapshot.rows, snapshot.liveTabs),
      );
    },
  );
  // Kept here: a row is rebuilt on every status change.
  const [hooks, setHooks] = createSignal<Record<string, Hooks>>({});
  const setHook = (agent: string, value: Hooks) =>
    setHooks((prev) => ({ ...prev, [agent]: value }));
  createEffect(
    () =>
      props.local
        ? [...new Set(rows().map((row) => row.silent))]
            .filter((id) =>
              AGENT_LAUNCHERS.some((a) => a.id === id && a.supportsHooks),
            )
            .sort()
            .join()
        : "",
    (key) => {
      const agents = key ? key.split(",") : [];
      setHooks((prev) =>
        Object.fromEntries(
          Object.entries(prev).filter(([agent]) => agents.includes(agent)),
        ),
      );
      let current = true;
      for (const agent of agents)
        void commands
          .agentHooksStatus(agent)
          .then((on) => {
            if (current)
              setHooks((prev) =>
                prev[agent] ? prev : { ...prev, [agent]: on ? "on" : "off" },
              );
          })
          .catch(() => undefined);
      return () => {
        current = false;
      };
    },
  );
  const enable = async (agent: string) => {
    setHook(agent, "enabling");
    try {
      await commands.agentEnableHooks(agent);
      setHook(agent, "enabled");
      return true;
    } catch (error) {
      setHook(agent, { error: String(error) });
      return false;
    }
  };
  const hookNote = (agent: string, name: string, managed: boolean) => {
    const state = hooks()[agent];
    const trust =
      agent === "codex"
        ? " Codex asks you to trust new hooks: allow them."
        : "";
    if (state === "enabled") return `Hooks are on. Restart ${name}.${trust}`;
    if (state === "on") {
      if (agent === "codex") {
        if (managed) return undefined;
        return "Codex reports its status after your first message. If it asks about hooks, allow them. If it stays at Starting, close Codex and run codex --no-daemon.";
      }
      return `Hooks are on, but ${name} has not reported yet.${trust}`;
    }
    return "Tyller's hooks are off, so Tyller only sees that it runs.";
  };
  const items = createMemo(() =>
    groupByTab(rows(), activity()).flatMap((group) =>
      group.leaves.map((leaf) => {
        const row = leaf.row as Row;
        // Prefer the folded, stale-replay-rejected status when we have one;
        // fall back to the live row for untracked leaves.
        const raw = leaf.activity?.raw ?? row.status;
        const status = row.asks
          ? "question"
          : row.free && stateText(raw) !== "Needs you"
            ? "free"
            : raw;
        // Its hooks are on but have not reported yet.
        const waits =
          status === "running" && !!row.silent && hooks()[row.silent] === "on";
        return {
          row,
          state: stateText(waits ? "starting" : status),
          updatedAt: row.child
            ? row.changedAt
            : (leaf.activity?.updatedAt ?? row.updatedAt),
        };
      }),
    ),
  );
  const twins = createMemo(() => lookalikes(items().map((item) => item.row)));
  const waiting = () =>
    items().filter((item) => item.state === "Needs you").length;
  const [minute, setMinute] = createSignal(0);
  const timer = setInterval(() => setMinute((n) => n + 1), 60_000);
  onCleanup(() => clearInterval(timer));
  return (
    <section
      aria-label="Workspace agents"
      class="h-full overflow-y-auto text-xs"
    >
      <h2 class="flex h-9 items-center gap-2 border-b border-koma-border px-2">
        Agents
        <span class="min-w-0 flex-1 truncate text-koma-dim">{props.name}</span>
        <Show when={waiting()}>
          <span
            role="img"
            aria-label={`${waiting()} ${waiting() === 1 ? "needs" : "need"} you`}
            title={`${waiting()} ${waiting() === 1 ? "needs" : "need"} you`}
            class="inline-flex shrink-0 items-center gap-1 tabular-nums text-amber-600 dark:text-amber-400"
          >
            <StateMark state="Needs you" />
            {waiting()}
          </span>
        </Show>
        <Show when={items().length}>
          <span
            role="img"
            aria-label={`${items().length} in all`}
            title={`${items().length} in all`}
            class="shrink-0 tabular-nums text-koma-dim"
          >
            {items().length}
          </span>
        </Show>
      </h2>
      <For
        each={items()}
        keyed={(item) => rowKey(item.row)}
        fallback={
          <div class="flex flex-col items-start gap-2 p-3 text-koma-dim">
            <p>
              No agents here yet: type claude or codex in a terminal, or launch
              one.
            </p>
            <Show when={props.launch}>
              <Button
                variant="outline"
                size="sm"
                onClick={() => props.launch?.()}
              >
                Launch agents
              </Button>
            </Show>
          </div>
        }
      >
        {(item, index) => {
          const row = () => item().row;
          const state = () => item().state;
          const since = () =>
            state() === "Quiet" && row().quietSince
              ? ` since ${clockTime(row().quietSince as number)}`
              : "";
          const twin = () => twins().get(rowKey(row()));
          const label = () =>
            [
              row().title,
              twin() ?? row().name,
              row().role === "coordinator" &&
                row().title !== "coordinator" &&
                "coordinator",
              `${state().toLowerCase()}${since()}`,
            ]
              .filter(Boolean)
              .join(", ");
          const second = () =>
            [/Needs you|Failed|Free/.test(state()) && state(), twin()].filter(
              Boolean,
            );
          const age = () => {
            const at =
              state() === "Quiet"
                ? (row().quietSince ?? item().updatedAt)
                : item().updatedAt;
            minute();
            return at ? formatAge(at, Date.now()) : "";
          };
          const active = () =>
            props.activeTab != null && row().tabId === props.activeTab;
          const hook = () => {
            const agent = row().silent;
            const status = agent ? hooks()[agent] : undefined;
            const text =
              agent && status && hookNote(agent, row().name, !!row().role);
            return agent && status && text
              ? { agent, status, text }
              : undefined;
          };
          const failure = () => {
            const status = hook()?.status;
            return typeof status === "object" ? status.error : undefined;
          };
          return (
            <div
              class={
                !row().role && items()[index() - 1]?.row.role ? "mt-2" : ""
              }
            >
              <div
                class={[
                  "group/agent relative flex min-h-7 items-center gap-1 pr-2 pointer-coarse:min-h-11",
                  active() ? "bg-koma-active" : "hover:bg-koma-hover",
                ]}
              >
                <Show when={row().child}>
                  <span
                    aria-hidden="true"
                    class="ml-4 w-px shrink-0 self-stretch bg-koma-border"
                  />
                </Show>
                {/* Its ::after covers the row, so the whole row opens the tab. */}
                <button
                  type="button"
                  data-agent-row={row().role ?? "other"}
                  data-child={row().child ? "true" : undefined}
                  aria-label={label()}
                  aria-current={active() ? "true" : undefined}
                  title={label()}
                  class="flex min-w-0 flex-1 items-center gap-1.5 py-1 pl-2 text-left outline-none after:absolute after:inset-0 focus-visible:after:ring-2 focus-visible:after:ring-inset focus-visible:after:ring-ring"
                  onClick={() => props.open(row().tabId, row().leafId)}
                >
                  <AgentMark agent={row().silent ?? row().name} size={14} />
                  <StateMark state={state()} />
                  <span class="min-w-0 flex-1">
                    <span class="flex items-center gap-1">
                      <span class="truncate">{row().title}</span>
                      <Show when={row().role === "coordinator"}>
                        <Icon
                          icon={HierarchyIcon}
                          size={12}
                          strokeWidth={1.75}
                          class="shrink-0 text-koma-dim"
                        />
                      </Show>
                    </span>
                    <Show when={second().length}>
                      <span
                        class={[
                          "block truncate text-[11px]",
                          state() === "Needs you"
                            ? "text-amber-600 dark:text-amber-400"
                            : state() === "Failed"
                              ? "text-destructive"
                              : "text-koma-dim",
                        ]}
                      >
                        {second().join(" · ")}
                      </span>
                    </Show>
                  </span>
                </button>
                <Show when={hook()}>
                  {(note) => (
                    <Popover
                      label={`Status of ${row().name}`}
                      align="end"
                      class="w-64 gap-2 p-3 text-xs"
                      trigger={({ id, open, toggle }) => (
                        <Button
                          variant="ghost"
                          size="icon-xs"
                          class="hit-dense z-10 text-koma-dim pointer-coarse:w-11"
                          aria-label={`About the status of ${row().title}`}
                          title={`About the status of ${row().title}`}
                          aria-haspopup="dialog"
                          aria-expanded={open() ? "true" : "false"}
                          aria-controls={open() ? id : undefined}
                          onClick={toggle}
                        >
                          <Icon
                            icon={InformationCircleIcon}
                            size={14}
                            strokeWidth={1.75}
                          />
                        </Button>
                      )}
                    >
                      {(close) => (
                        <>
                          <p role="status" class="break-words">
                            {note().text}
                          </p>
                          <Show
                            when={
                              note().status !== "on" &&
                              note().status !== "enabled"
                            }
                          >
                            <Button
                              variant="outline"
                              size="sm"
                              class="self-start"
                              disabled={note().status === "enabling"}
                              onClick={() =>
                                // Closed on failure: it would cover the alert.
                                void enable(note().agent).then(
                                  (done) => done || close(),
                                )
                              }
                            >
                              {note().status === "enabling"
                                ? "Turning on"
                                : "Turn on status"}
                            </Button>
                          </Show>
                        </>
                      )}
                    </Popover>
                  )}
                </Show>
                <Show when={canAdopt(row())}>
                  <DropdownMenu
                    label={`Actions for ${row().title}`}
                    align="end"
                    trigger={({ id, triggerId, open, toggle, onKeyDown }) => (
                      <Button
                        id={triggerId}
                        variant="ghost"
                        size="icon-xs"
                        class="hit-dense z-10 text-koma-dim opacity-0 group-hover/agent:opacity-100 group-focus-within/agent:opacity-100 aria-expanded:opacity-100 pointer-coarse:w-11 pointer-coarse:opacity-100"
                        aria-label={`Actions for ${row().title}`}
                        title={`Actions for ${row().title}`}
                        aria-haspopup="menu"
                        aria-expanded={open() ? "true" : "false"}
                        aria-controls={open() ? id : undefined}
                        onClick={toggle}
                        onKeyDown={onKeyDown}
                      >
                        <Icon
                          icon={MoreHorizontalIcon}
                          size={14}
                          strokeWidth={1.75}
                        />
                      </Button>
                    )}
                  >
                    {() => (
                      <MenuItem
                        onSelect={() => {
                          const { tabId, leafId } = row();
                          if (leafId != null) void adopt(tabId, leafId);
                        }}
                      >
                        Let it use workers
                      </MenuItem>
                    )}
                  </DropdownMenu>
                </Show>
                <Show when={age()}>
                  <span class="min-w-[3ch] shrink-0 text-right text-[11px] tabular-nums text-koma-dim">
                    {age()}
                  </span>
                </Show>
              </div>
              <Show when={failure()}>
                <p
                  role="alert"
                  class="select-text break-words px-2 pb-1.5 text-[11px] text-destructive"
                >
                  Could not turn on hooks: {failure()}
                </p>
              </Show>
            </div>
          );
        }}
      </For>
      <Show when={adoptError()}>
        <p role="alert" class="select-text break-words p-2 text-destructive">
          {adoptError()}
        </p>
      </Show>
    </section>
  );
}
