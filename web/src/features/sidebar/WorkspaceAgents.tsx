import { statusLabel } from "@/features/orchestration/TaskStatus";
import {
  type AgentEntity_Serialize,
  commands,
  type Tab_Serialize,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { AGENT_LAUNCHERS } from "@/features/agents";
import { type ActivityState, foldActivity, groupByTab, stateText } from "@/features/agents/monitor/activity";
import { AgentMark } from "@/features/header/AgentMark";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { Popover } from "@/ui/popover";
import { isCoordinator } from "@/features/orchestration/coordinatorTab";
import type { RemoteTab } from "@/web/tabs";
import { HierarchyIcon, InformationCircleIcon, MoreHorizontalIcon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";
import { workspaceAgents, arrangeWorkspaceAgents, lookalikes, StateMark, rowKey, clockTime, formatAge } from "./WorkspaceAgentRows";
import type { WorkersBoard, Row, Hooks } from "./WorkspaceAgentRows";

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
    !row.role &&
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
        // Worker task updates supersede terminal hooks, including delayed idle events.
        if (row.role === "worker") return {
          row, state: row.taskStatus ? statusLabel(row.taskStatus) : stateText(row.status),
          updatedAt: row.changedAt,
        };
        const status = leaf.activity?.raw ?? row.status;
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
      aria-label="Terminal agents"
      class="h-full overflow-y-auto text-xs"
    >
      <h2 class="flex h-9 items-center gap-2 border-b border-koma-border px-2">
        Terminals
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
            <p>No terminal agents in this Space.</p>
            <Show when={props.launch && !props.tabs.some((tab) => tab.id === props.activeTab && isCoordinator(tab))}>
              <Button
                variant="outline"
                size="sm"
                onClick={() => props.launch?.()}
              >
                Launch terminal agent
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

export type { WorkersBoard } from "./WorkspaceAgentRows";

export { arrangeWorkspaceAgents } from "./WorkspaceAgentRows";

export { formatAge } from "./WorkspaceAgentRows";

export { workspaceAgents } from "./WorkspaceAgentRows";
