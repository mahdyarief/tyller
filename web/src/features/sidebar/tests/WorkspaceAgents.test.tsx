import type { AgentEntity_Serialize, Tab_Serialize } from "@/core/commands";
import {
  agentSettings,
  saveAgentSettings,
} from "@/features/agents/lib/agentStore";
import { normalizeAgentSettings } from "@/features/agents/lib/profiles";
import type { RemoteTab } from "@/web/tabs";
import { CommandIcon } from "@hugeicons/core-free-icons";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { SidebarRail } from "../SidebarRail";
import WorkspaceAgents, {
  formatAge,
  type WorkersBoard,
  workspaceAgents,
} from "../WorkspaceAgents";

const mocks = vi.hoisted(() => ({
  agentHooksStatus: vi.fn(),
  agentEnableHooks: vi.fn(),
  settingsUpdate: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands: mocks }));

afterEach(() => {
  vi.resetAllMocks();
  cleanup();
  localStorage.clear();
});
const tabs = [1, 2, 3].map((id) => ({
  id,
  title: `Tab ${id}`,
  kind: "terminal",
  private: id === 3,
})) as Tab_Serialize[];

const entity = (over: Partial<AgentEntity_Serialize> = {}) =>
  ({
    ptyId: null,
    tabId: 1,
    leafId: 7,
    activity: null,
    session: {
      ptyId: 1,
      paneId: null,
      agent: "claude",
      state: "working",
      waitingReason: null,
      sessionId: null,
      transcriptPath: null,
      cwd: null,
      lastMessage: null,
      lastPrompt: null,
      currentTool: null,
      runningTools: {},
      subagents: {},
      pendingPermissions: [],
      turn: 0,
      provenance: "hook",
      startedAt: 1000,
      updatedAt: 2000,
      stateSince: 1500,
      attentionSince: null,
    },
    managed: null,
    ...over,
  }) as AgentEntity_Serialize;

const remote = (over: Partial<RemoteTab> = {}) =>
  ({
    window: "main",
    id: 1,
    title: "Tab 1",
    kind: "terminal",
    spaceId: "here",
    agent: { kind: "codex", state: "working" },
    ...over,
  }) as RemoteTab;

it("limits remote status to non-private tabs in this workspace", () => {
  const remoteTabs = tabs.map((tab) => ({
    ...tab,
    window: "main",
    spaceId: tab.id === 2 ? "other" : "here",
    agent: { kind: "codex", state: "working" },
  })) as RemoteTab[];
  expect(workspaceAgents("here", tabs, undefined, remoteTabs)).toEqual([
    { tabId: 1, name: "Codex", title: "Tab 1", status: "working" },
  ]);
});

it("dedupes the same active leaf across native entity and remote snapshot", () => {
  const remoteTabs = [
    remote({
      agent: { kind: "codex", state: "working", pane: 7 },
      panes: [{ leafId: 7, ptyId: 1, active: true }],
    }),
    remote({ agent: { kind: "codex", state: "working" } }),
  ];
  expect(
    workspaceAgents("here", tabs, { a: entity(), b: entity() }, [
      remoteTabs[0],
    ]),
  ).toEqual([
    {
      tabId: 1,
      leafId: 7,
      title: "Tab 1",
      name: "Claude Code",
      status: "working",
      updatedAt: 2000,
    },
  ]);
});

it("keeps split-pane agents separate and dedupes only the active leaf", () => {
  const remoteTabs = [
    remote({
      agent: { kind: "codex", state: "attention", pane: 8 },
      panes: [
        { leafId: 8, ptyId: 2, active: false },
        { leafId: 7, ptyId: 1, active: true },
      ],
    }),
  ];
  const rows = workspaceAgents(
    "here",
    tabs,
    {
      a: entity(),
      b: entity({
        leafId: 8,
        session: { ...entity().session!, agent: "codex" },
      }),
    },
    remoteTabs,
  );
  expect(rows.map((r) => [r.leafId, r.name, r.status])).toEqual([
    [7, "Claude Code", "working"],
    [8, "Codex", "working"],
  ]);
});

it("attributes a remote-only tab to its agent pane, not the active pane", () => {
  const open = vi.fn();
  const remoteTabs = [
    remote({
      agent: { kind: "codex", state: "working", pane: 4 },
      panes: [
        { leafId: 4, ptyId: 1, active: false },
        { leafId: 9, ptyId: 2, active: true },
      ],
    }),
  ];
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      remoteTabs={remoteTabs}
      open={open}
    />
  ));
  fireEvent.click(ui.getByRole("button", { name: /Codex/ }));
  expect(open).toHaveBeenCalledWith(1, 4);
});

it("drops private, foreign and stale agents", async () => {
  expect(
    workspaceAgents(
      "here",
      tabs,
      {
        privateTab: entity({ tabId: 3, leafId: 1 }),
        foreign: entity({ tabId: 5, leafId: 2 }),
      },
      [remote({ spaceId: "other" }), remote({ id: 3 })],
    ),
  ).toEqual([]);

  const [entities, setEntities] = createSignal<
    Record<string, AgentEntity_Serialize> | undefined
  >({ a: entity() });
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={entities()}
      open={vi.fn()}
    />
  ));
  expect(ui.getByRole("button", { name: /Claude Code/ })).toBeTruthy();
  setEntities({});
  await vi.waitFor(() =>
    expect(ui.queryByRole("button", { name: /Claude Code/ })).toBeNull(),
  );
  expect(ui.getByText(/^No terminal agents in this Space/)).toBeTruthy();
});

it("opens the native agent pane and excludes absent tabs", () => {
  const open = vi.fn();
  const agent = {
    tabId: 1,
    leafId: 7,
    session: { agent: "claude", state: "working" },
  } as AgentEntity_Serialize;
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={{ a: agent, b: { ...agent, tabId: 9 } }}
      open={open}
    />
  ));
  fireEvent.click(ui.getByRole("button", { name: /Claude Code/ }));
  expect(open).toHaveBeenCalledWith(1, 7);
});

it("shows the accepted status, not a stale out-of-order replay", async () => {
  const done = entity({
    session: { ...entity().session!, state: "done", updatedAt: 3000 },
  });
  const stale = entity({
    session: { ...entity().session!, state: "working", updatedAt: 2000 },
  });
  const [entities, setEntities] = createSignal<
    Record<string, AgentEntity_Serialize> | undefined
  >({ a: done });
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={entities()}
      open={vi.fn()}
    />
  ));
  const label = () =>
    ui.getByRole("button", { name: /Claude Code/ }).getAttribute("aria-label");
  await vi.waitFor(() => expect(label()).toContain("done"));
  setEntities({ a: stale });
  // The stale replay is folded away, so the accepted `done` stays displayed.
  await new Promise((r) => setTimeout(r, 0));
  expect(label()).toBe("Tab 1, Claude Code, done");
});

it("formats a short age", () => {
  expect(formatAge(1000, 1000)).toBe("now");
  expect(formatAge(2000, 1000)).toBe("now");
  expect(formatAge(1000, 121_000)).toBe("2m");
  expect(formatAge(1000, 1000 + 3 * 3_600_000)).toBe("3h");
  expect(formatAge(1000, 1000 + 2 * 86_400_000)).toBe("2d");
});

it("restores visible icons in order, dropping duplicate and stale ids", () => {
  localStorage.setItem(
    "tyller.sidebar.native",
    "agents,missing,agents,explorer,desktop",
  );
  const ui = render(() => <SidebarRail agentsEnabled view="agents" onSelect={vi.fn()} />);
  expect(
    ui.getAllByRole("button").map((b) => b.getAttribute("aria-label")),
  ).toEqual(["Terminals", "Files", "Customize sidebar"]);
});

it("shows the coordinator, its workers indented once, then other agents", () => {
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={{
        worker: entity({
          tabId: 2,
          leafId: 8,
          session: { ...entity().session!, agent: "codex" },
        }),
        other: entity({
          tabId: 1,
          leafId: 7,
          session: { ...entity().session!, agent: "grok", state: "idle" },
        }),
      }}
      workers={{
        coordinator: {
          tabId: 9,
          name: "coordinator",
          state: "running",
          provider: "claude",
        },
        children: [
          {
            tabId: 2,
            tabName: "backend",
            provider: "codex",
            status: "running",
          },
          { tabId: 4, tabName: "tests", provider: "codex", status: "running" },
        ],
      }}
      open={vi.fn()}
    />
  ));
  const labels = ui
    .getAllByRole("button")
    .map((button) => button.getAttribute("data-agent-row"));
  expect(labels).toEqual(["coordinator", "worker", "worker", "other"]);
  const rows = ui.getAllByRole("button", { name: /Codex|Claude Code|Grok/ });
  // One button per agent: worker tab 2 from entities and from the list is one row.
  const codex = rows.filter((row) =>
    row.getAttribute("aria-label")?.includes("Codex"),
  );
  expect(codex).toHaveLength(2);
  expect(codex[0].getAttribute("data-child")).toBe("true");
  const grok = rows.find((row) =>
    row.getAttribute("aria-label")?.includes("Grok"),
  )!;
  expect(grok.getAttribute("data-child")).toBeNull();
});

it("offers Let it use workers to other detected agents in a local Space", async () => {
  const adopt = vi.fn();
  const entities = {
    coordinator: entity({ tabId: 1, leafId: 7 }),
    other: entity({
      tabId: 2,
      leafId: 8,
      session: { ...entity().session!, agent: "codex" },
    }),
  };
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={entities}
      workers={{
        coordinator: {
          tabId: 1,
          name: "coordinator",
          state: "ended",
          provider: "claude",
        },
        children: [],
      }}
      local
      adopt={adopt}
      open={vi.fn()}
    />
  ));
  // Only the agent outside the team has the menu.
  fireEvent.click(ui.getByRole("button", { name: /^Actions for/ }));
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Let it use workers" }),
  );
  expect(adopt).toHaveBeenCalledWith(2, 8);
  cleanup();

  const remote = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={entities}
      workers={{
        coordinator: {
          tabId: 1,
          name: "coordinator",
          state: "ended",
          provider: "claude",
        },
        children: [],
      }}
      local={false}
      adopt={adopt}
      open={vi.fn()}
    />
  ));
  expect(remote.queryByRole("button", { name: /^Actions for/ })).toBeNull();
});

it("hides Let it use workers while a coordinator runs and shows it after it ended", () => {
  const [workers, setWorkers] = createSignal<WorkersBoard>({
    coordinator: {
      tabId: 1,
      name: "coordinator",
      state: "running",
      provider: "claude",
    },
    children: [],
  });
  const entities = {
    coordinator: entity({ tabId: 1, leafId: 7 }),
    other: entity({
      tabId: 2,
      leafId: 8,
      session: { ...entity().session!, agent: "codex" },
    }),
  };
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={entities}
      workers={workers()}
      local
      adopt={vi.fn()}
      open={vi.fn()}
    />
  ));
  expect(ui.queryByRole("button", { name: "Let it use workers" })).toBeNull();
  setWorkers({
    coordinator: {
      tabId: 1,
      name: "coordinator",
      state: "ended",
      provider: "claude",
    },
    children: [],
  });
  flush();
  expect(ui.getByRole("button", { name: "Actions for Tab 2" })).toBeTruthy();
});

it("offers no button for an agent without a known pane", () => {
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      remoteTabs={[remote({ agent: { kind: "codex", state: "working" } })]}
      local
      adopt={vi.fn()}
      open={vi.fn()}
    />
  ));
  expect(ui.getByRole("button", { name: /Codex/ })).toBeTruthy();
  expect(ui.queryByRole("button", { name: "Let it use workers" })).toBeNull();
});

const silent = (agent = "codex") => ({
  a: entity({
    session: {
      ...entity().session!,
      agent,
      state: "starting",
      provenance: "process",
    },
  }),
});
const panel = (props: Partial<Parameters<typeof WorkspaceAgents>[0]> = {}) =>
  render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={silent()}
      open={vi.fn()}
      local
      {...props}
    />
  ));

const openNote = async (ui: ReturnType<typeof panel>) =>
  fireEvent.click(
    await ui.findByRole("button", { name: "About the status of Tab 1" }),
  );

it("offers one button for missing hooks and says what to do next", async () => {
  mocks.agentHooksStatus.mockResolvedValue(false);
  mocks.agentEnableHooks.mockResolvedValue(null);
  const ui = panel();
  expect(ui.getByRole("button", { name: /Codex, running/ })).toBeTruthy();
  await openNote(ui);
  const button = await screen.findByRole("button", { name: "Turn on status" });
  expect(mocks.agentEnableHooks).not.toHaveBeenCalled();
  fireEvent.click(button);
  await screen.findByText(/Restart Codex.*trust new hooks/);
  expect(mocks.agentEnableHooks).toHaveBeenCalledExactlyOnceWith("codex");
  expect(screen.queryByRole("button", { name: "Turn on status" })).toBeNull();
});

it("lists a typed custom agent with its own name and icon", () => {
  const before = agentSettings();
  saveAgentSettings(
    normalizeAgentSettings({
      custom: [
        {
          id: "custom-ab12",
          label: "Aider",
          command: "aider",
          icon: "commandcode",
        },
      ],
    }),
  );
  flush();
  const ui = panel({ entities: silent("custom-ab12") });
  const row = ui.getByRole("button", { name: /Aider, running/ });
  const paths = [...row.querySelectorAll("svg path")].map((path) =>
    path.getAttribute("d"),
  );
  expect(paths).toContain(CommandIcon[0]![1].d);
  cleanup();
  const antigravity = panel({ entities: silent("antigravity") });
  antigravity.getByRole("button", { name: /Antigravity, running/ });
  saveAgentSettings(before);
  flush();
});

it("says installed hooks are silent instead of offering them", async () => {
  mocks.agentHooksStatus.mockResolvedValue(true);
  const ui = panel();
  await openNote(ui);
  await screen.findByText(
    "Codex reports its status after your first message. If it asks about hooks, allow them. If it stays at Starting, close Codex and run codex --no-daemon.",
  );
  expect(screen.queryByText(/has not reported/)).toBeNull();
  // It can report, and has not yet.
  expect(ui.getByLabelText("Tab 1, Codex, starting")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Turn on status" })).toBeNull();
});

it("does not put the Codex hint beside a Tyller-started worker or coordinator", async () => {
  mocks.agentHooksStatus.mockResolvedValue(true);
  const ui = panel({
    workers: {
      coordinator: {
        tabId: 1,
        name: "lead",
        state: "running",
        provider: "codex",
      },
      children: [],
    },
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  flush();
  expect(mocks.agentHooksStatus).toHaveBeenCalled();
  expect(ui.queryByRole("button", { name: /^About the status/ })).toBeNull();
});

it("keeps the old silent text for another agent", async () => {
  mocks.agentHooksStatus.mockResolvedValue(true);
  const ui = panel({ entities: silent("claude") });
  await openNote(ui);
  await screen.findByText(
    /Hooks are on, but Claude Code has not reported yet\./,
  );
});

it("removes the note once Codex reports", async () => {
  mocks.agentHooksStatus.mockResolvedValue(true);
  const [entities, setEntities] = createSignal<
    Record<string, AgentEntity_Serialize> | undefined
  >(silent());
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={entities()}
      open={vi.fn()}
      local
    />
  ));
  await openNote(ui);
  await screen.findByText(/Codex reports its status after your first message/);
  setEntities({
    a: entity({
      session: { ...entity().session!, agent: "codex", state: "working" },
    }),
  });
  await vi.waitFor(() =>
    expect(screen.queryByText(/Codex reports/)).toBeNull(),
  );
  expect(ui.queryByRole("button", { name: /^About the status/ })).toBeNull();
  expect(ui.getByRole("button", { name: /Codex/ })).toBeTruthy();
});

it("keeps the button and shows why turning on failed", async () => {
  mocks.agentHooksStatus.mockResolvedValue(false);
  mocks.agentEnableHooks.mockRejectedValue("not allowed");
  const ui = panel();
  await openNote(ui);
  fireEvent.click(
    await screen.findByRole("button", { name: "Turn on status" }),
  );
  expect((await ui.findByRole("alert")).textContent).toContain("not allowed");
  await vi.waitFor(() =>
    expect(screen.queryByRole("button", { name: "Turn on status" })).toBeNull(),
  );
  await openNote(ui);
  await screen.findByRole("button", { name: "Turn on status" });
  expect(screen.getByText(/Tyller only sees that it runs/)).toBeTruthy();
  expect(screen.getByRole("button", { name: "Turn on status" })).toBeTruthy();
});

it("asks nothing about reporting, hookless or distant agents", async () => {
  panel({ entities: { a: entity() } });
  panel({ entities: silent("grok") });
  panel({ local: false });
  await new Promise((r) => setTimeout(r, 0));
  expect(mocks.agentHooksStatus).not.toHaveBeenCalled();
});

it("shows a silent agent of a browser tab as running", () => {
  const rows = workspaceAgents("here", tabs, undefined, [
    remote({ agent: { kind: "codex", state: "idle", silent: true } }),
  ]);
  expect(rows[0]).toMatchObject({ status: "running", silent: "codex" });
});

it("shows only the present state of an agent that went through several", () => {
  const at = (state: string, updatedAt: number) => ({
    a: entity({
      session: { ...entity().session!, state, updatedAt } as never,
    }),
  });
  const [entities, setEntities] = createSignal(at("idle", 1));
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={entities()}
      open={vi.fn()}
    />
  ));
  const row = () =>
    ui.getByRole("button", { name: /Claude Code/ }).getAttribute("aria-label");
  expect(row()).toBe("Tab 1, Claude Code, idle");
  let time = 1;
  for (const [state, text] of [
    ["working", "running"],
    ["needs-approval", "needs you"],
    ["done", "done"],
    ["idle", "idle"],
  ]) {
    setEntities(at(state, ++time));
    flush();
    expect(row()).toBe(`Tab 1, Claude Code, ${text}`);
  }
});

it("omits the terminal launcher while chatting", () => {
  const ui = panel({
    entities: {},
    launch: vi.fn(),
    activeTab: 4,
    tabs: [{ id: 4, kind: "preview", url: "tyller://Coordinator" } as Tab_Serialize],
  });
  expect(ui.getByText("No terminal agents in this Space.")).toBeTruthy();
  expect(ui.queryByRole("button", { name: "Launch terminal agent" })).toBeNull();
});

it("opens the launcher from the empty panel", () => {
  const launch = vi.fn();
  const ui = panel({ entities: {}, launch });
  fireEvent.click(ui.getByRole("button", { name: "Launch terminal agent" }));
  expect(launch).toHaveBeenCalledOnce();
});

it("shows Freebuff as running or quiet, never as done, and offers no hooks", () => {
  const since = new Date(2026, 0, 2, 14, 3).getTime();
  const freebuff = (quietSince: number | null, updatedAt: number) => {
    const base = entity();
    return entity({
      activity: "idle",
      session: {
        ...base.session!,
        agent: "freebuff",
        state: "starting",
        provenance: "process",
        quietSince,
        updatedAt,
      },
    });
  };
  const [entities, setEntities] = createSignal({ a: freebuff(null, 1) });
  const ui = render(() => (
    <WorkspaceAgents
      spaceId="here"
      name="Here"
      tabs={tabs}
      entities={entities()}
      open={vi.fn()}
      local
    />
  ));
  const row = () =>
    ui.getByRole("button", { name: /Freebuff/ }).getAttribute("aria-label");
  expect(row()).toBe("Tab 1, Freebuff, running");
  setEntities({ a: freebuff(since, 2) });
  flush();
  expect(row()).toMatch(/^Tab 1, Freebuff, quiet since \D*0?(14|2):03/);
  setEntities({ a: freebuff(null, 3) });
  flush();
  // No trail of states that only say whether it prints.
  expect(row()).toBe("Tab 1, Freebuff, running");
  expect(mocks.agentHooksStatus).not.toHaveBeenCalled();

  const remoteRow = workspaceAgents("here", tabs, undefined, [
    remote({
      agent: {
        kind: "freebuff",
        state: "quiet",
        silent: true,
        pane: 7,
        quietSince: since,
      },
    }),
  ])[0];
  expect(remoteRow).toMatchObject({ status: "quiet", quietSince: since });
});

it("gives each state its own mark and words only what needs a look", () => {
  const at = (state: string) => ({
    a: entity({ session: { ...entity().session, state } as never }),
  });
  const [entities, setEntities] = createSignal(at("working"));
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={entities()}
      open={vi.fn()}
    />
  ));
  const row = ui.getByRole("button", { name: /Claude Code/ });
  const mark = () => row.querySelector("[data-state]") as HTMLElement;
  expect(mark().className).toContain("animate-spin");
  expect(mark().className).toContain("motion-reduce:animate-none");
  expect(row.textContent).toBe("Tab 1");
  const shapes = new Set([mark().innerHTML]);
  let updatedAt = 3000;
  for (const [state, text] of [
    ["needs-approval", "Tab 1Needs you"],
    ["error", "Tab 1Failed"],
    ["done", "Tab 1"],
    ["idle", "Tab 1"],
    ["ended", "Tab 1"],
  ]) {
    const next = at(state);
    (next.a.session as { updatedAt: number }).updatedAt = ++updatedAt;
    setEntities(next);
    flush();
    // The row is kept, so focus and an open popover survive an update.
    expect(ui.getByRole("button", { name: /Claude Code/ })).toBe(row);
    expect(row.textContent).toBe(text);
    expect(mark().className).not.toContain("animate-spin");
    shapes.add(mark().innerHTML);
  }
  expect(shapes.size).toBe(6);
});

it("counts agents, tells twins apart and marks the active tab", () => {
  const session = entity().session!;
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      activeTab={2}
      entities={{
        a: entity(),
        b: entity({ leafId: 8 }),
        c: entity({
          tabId: 2,
          leafId: 9,
          session: { ...session, state: "attention" as never },
        }),
      }}
      open={vi.fn()}
    />
  ));
  expect(ui.getByLabelText("3 in all")).toBeTruthy();
  expect(ui.getByLabelText("1 needs you").textContent).toBe("1");
  expect(ui.getByLabelText("Tab 1, Claude Code 1, running")).toBeTruthy();
  expect(ui.getByLabelText("Tab 1, Claude Code 2, running")).toBeTruthy();
  const active = ui.getByLabelText("Tab 2, Claude Code, needs you");
  expect(active.getAttribute("aria-current")).toBe("true");
  expect(ui.container.querySelectorAll("[aria-current]")).toHaveLength(1);
});

it("shows a worker that asked as needing the person, whatever its hooks say", () => {
  const board = (status: string): WorkersBoard => ({
    coordinator: { tabId: 1, name: "coordinator", state: "running" },
    children: [{ tabId: 2, title: "Fix it", tabName: "helper", status }],
  });
  const session = { ...entity().session!, state: "idle" as never };
  const [workers, setWorkers] = createSignal(board("question"));
  const ui = render(() => (
    <WorkspaceAgents
      name="Research"
      spaceId="here"
      tabs={tabs}
      entities={{ a: entity({ tabId: 2, leafId: 8, session }) }}
      workers={workers()}
      open={vi.fn()}
    />
  ));
  expect(ui.getByLabelText("Fix it, Claude Code, needs you")).toBeTruthy();
  expect(ui.getByLabelText("1 needs you")).toBeTruthy();
  setWorkers(board("reported"));
  flush();
  expect(ui.getByLabelText("Fix it, Claude Code, reported")).toBeTruthy();
  expect(ui.queryByLabelText(/needs? you$/)).toBeNull();
  setWorkers(board("free"));
  flush();
  expect(ui.getByLabelText("Fix it, Claude Code, free").textContent).toContain(
    "Free",
  );
});

it("shows a worker's age from the worker list on desktop and /app", () => {
  const workers = (updatedAt?: number): WorkersBoard => ({
    coordinator: { tabId: 1, name: "coordinator", state: "running" },
    children: [
      {
        tabId: 2,
        title: "Fix it",
        tabName: "helper",
        status: "running",
        updatedAt,
      },
    ],
  });
  const age = (updatedAt: number | undefined, desktop: boolean) => {
    const ui = panel({
      entities: desktop ? { a: entity({ tabId: 2, leafId: 8 }) } : undefined,
      workers: workers(updatedAt),
    });
    const row = ui.getByRole("button", { name: /^Fix it/ });
    const text = row.parentElement?.textContent;
    cleanup();
    return text;
  };
  const at = Date.now() - 5 * 60_000;
  expect(age(at, true)).toBe("Fix it5m");
  expect(age(at, false)).toBe("Fix it5m");
  expect(age(undefined, true)).toBe("Fix it");
  expect(age(undefined, false)).toBe("Fix it");
});

it("counts the age from the present, also between two minutes", () => {
  vi.useFakeTimers();
  try {
    const start = Date.now();
    const at = (quietSince: number | null, updatedAt: number) => ({
      a: entity({
        session: {
          ...entity().session,
          state: "starting",
          quietSince,
          updatedAt,
        } as never,
      }),
    });
    const [entities, setEntities] = createSignal(at(null, start));
    const ui = render(() => (
      <WorkspaceAgents
        name="Research"
        spaceId="here"
        tabs={tabs}
        entities={entities()}
        open={vi.fn()}
      />
    ));
    const age = () =>
      ui.getByRole("button", { name: /Claude Code/ }).nextElementSibling
        ?.textContent;
    expect(age()).toBe("now");
    vi.advanceTimersByTime(119_000);
    // Quiet for 61 s, although the last tick was 59 s ago.
    setEntities(at(start + 58_000, start + 119_000));
    flush();
    expect(age()).toBe("1m");
    vi.advanceTimersByTime(61_000);
    flush();
    expect(age()).toBe("2m");
  } finally {
    vi.useRealTimers();
  }
});
