// @vitest-environment jsdom
import { coordinatorReply } from "@/features/orchestration/tests/fixtures/coordinator";
import { reply } from "@/features/orchestration/coordinator-chat/fixtures";
import { App } from "@/app/App";
import { commands } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { DEFAULT_AGENT_SETTINGS, saveAgentSettings } from "@/features/agents";
import { hostBuiltins, hostDefaults } from "@/features/agents/tests/hostAgents";
import {
  registerRemotePty,
  setRemotePtyModel,
} from "@/web/terminal/remoteFileDrop";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const helpers = vi.hoisted(() => ({
  invoke: vi.fn(),
  sendInput: vi.fn(),
  focusTab: vi.fn(),
  worker: ((_request: unknown) => undefined) as (request: any) => unknown,
  tabs: [] as any[],
}));

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => true,
  invoke: helpers.invoke,
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/event")>()),
  listen: vi.fn(async () => vi.fn()),
}));
vi.mock("@/features/theme/ThemeProvider", () => ({
  useTheme: () => ({ themeId: "tyller-default", customThemes: [] }),
}));
vi.mock("@tauri-apps/api/path", () => ({
  homeDir: vi.fn(async () => "/home"),
}));
vi.mock("@/features/settings/appearance/themeEditBridge", () => ({
  installThemeEditing: vi.fn(),
}));
vi.mock("@/app/windowLifecycle", () => ({
  createWindowLifecycle: () => ({
    close: { pending: () => null, request: vi.fn(), cancel: vi.fn() },
  }),
}));
vi.mock("@/web/api", async (original) => ({
  ...(await original<typeof import("@/web/api")>()),
  sendInput: helpers.sendInput,
}));
vi.mock("@/web/terminal/RemoteTerminal", () => ({
  RemoteTerminalView: () => null,
}));
vi.mock("@/core/commands", () => ({
  commands: {
    openSettingsWindow: vi.fn(async () => null),
    controlFrontendReady: vi.fn(async () => {}),
    workspaceCommand: vi.fn(async () => null),
    workspacePane: vi.fn(async () => null),
    workspaceClosePlan: vi.fn(async () => ({
      closeTabIds: [],
      leafIds: [],
      busyLeafIds: [],
      dirtyTabIds: [],
      affectedSpaceIds: [],
      closeWindow: false,
    })),
    scmGetTarget: vi.fn(async () => null),
    scmPlanContext: vi.fn(async () => ({
      live: true,
      summaryPath: "/work",
      graphPath: "/work",
    })),
    fsWarmIndex: vi.fn(async () => null),
    paletteQuery: vi.fn(),
    paletteRecordUse: vi.fn(async () => null),
    scmOpen: vi.fn(async () => ({ summaryTopic: "git:1", repoRoot: "/work" })),
    ptyShellName: vi.fn(async () => "sh"),
    ptyListShells: vi.fn(async () => []),
    explorerOpen: vi.fn(async () => "root-id"),
    explorerSetExpanded: vi.fn(async () => null),
    explorerSetPreferences: vi.fn(async () => null),
    settingsUpdate: vi.fn(async () => null),
    hostSetEnabled: vi.fn(async () => null),
    hostDetached: vi.fn(async () => []),
    agentFocus: vi.fn(async () => null),
    agentDecisionsReady: vi.fn(async () => null),
  },
  setRenderedWorkspaceStamp: vi.fn(),
  renderedWorkspaceStamp: vi.fn(() => null),
  useWorkspaceStamp: vi.fn(() => () => null),
}));
vi.mock("@/web/remoteApi", () => ({
  scmOpenScoped: vi.fn(async () => null),
  fsReadFileScoped: vi.fn(async () => null),
  fsListDirsScoped: vi.fn(async () => null),
  gitDiffScoped: vi.fn(async () => null),
  sysResourceSnapshot: vi.fn(async () => null),
  workspacePathOpen: vi.fn(async () => ({ open: false, anotherSpace: false })),
}));

const topics = vi.hoisted(() => ({
  read: ((_name: string) => undefined) as (name: string) => unknown,
}));
vi.mock("@/core/state", () => ({
  useTopic: (name: string) => ({
    get value() {
      return topics.read(name);
    },
  }),
  useStateStreamToken: () => () => "session",
}));

const stamp = { bootId: "boot", rev: "1" };
const space = (
  id: string,
  name: string,
  orchestration?: {
    enabled: boolean;
    revision: number;
    activationEpoch: number;
  },
  manage = true,
) => ({
  id,
  name,
  root: "/work",
  env: { kind: "local" },
  orchestration,
  orchestrationManage: manage,
});
const tab = (id: number, leafId: number) => ({
  id,
  kind: "terminal",
  title: `Tab ${id}`,
  activeLeafId: leafId,
  blocks: false,
  private: false,
  cold: false,
  cwd: "/work",
  tree: { kind: "leaf", id: leafId, slotId: null, cwd: "/work" },
});
const snapshot = () => ({ tabs: helpers.tabs, version: null });
const fakeTabs = {
  createTabsSnapshot: () => ({ snapshot }),
  createRemoteTabActions: () => ({
    focusTab: helpers.focusTab,
    closeTab: vi.fn(),
    newTab: vi.fn(),
    switchSpace: vi.fn(),
    allowInput: () => true,
    launchAgents: vi.fn(),
  }),
  createHeldSpaces: () => undefined,
} as unknown as typeof import("@/web/tabs");

let publish: (value: Record<string, unknown>) => void;
let store: () => Record<string, unknown> = () => ({});
beforeEach(() => {
  saveAgentSettings({ ...DEFAULT_AGENT_SETTINGS, builtins: hostBuiltins });
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
      unobserve() {}
    },
  );
  const [value, setValue] = createSignal<Record<string, unknown>>({});
  store = value;
  publish = (next) => {
    setValue(next);
    flush();
  };
  topics.read = (name: string) => store()[name];
  helpers.tabs = [];
  helpers.invoke.mockReset();
  helpers.invoke.mockImplementation(async (cmd: string, args: any) => {
    if (cmd === "coordinator_chat")
      return reply({ change: { activationEpoch: args.request.activationEpoch, revision: 1, generation: 2 } });
    if (cmd === "orchestration_workers") {
      const result = helpers.worker(args?.request);
      if (result !== undefined) return result;
      return { runs: [] };
    }
    return null;
  });
  helpers.worker = () => undefined;
  helpers.focusTab.mockReset();
  helpers.sendInput.mockReset();
  helpers.sendInput.mockResolvedValue(undefined);
  vi.mocked(commands.workspaceCommand).mockReset();
  vi.mocked(commands.workspaceCommand).mockResolvedValue(null as never);
});

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

function headerAgents(view: ReturnType<typeof render>) {
  return view.getByTitle("Open Coordinator");
}

// Panel layout tests exercise the same action as the chat Tasks button.
let togglePanelAction: () => void;
vi.mock("@/app/appWorkers", async (original) => {
  const { createAppWorkers } = await original<typeof import("@/app/appWorkers")>();
  return {
    createAppWorkers(app: Parameters<typeof createAppWorkers>[0]) {
      const workers = createAppWorkers(app);
      togglePanelAction = workers.toggleAgentsPanel;
      return workers;
    },
  };
});
function togglePanel() {
  togglePanelAction();
  flush();
}

async function openControls(view: ReturnType<typeof render>) {
  fireEvent.click(headerAgents(view));
  expect(commands.workspaceCommand).toHaveBeenCalledWith({
    kind: "openTab", spaceId: "a", activate: true,
    tab: { kind: "preview", url: "tyller://Coordinator" },
  });
  const old = store()["space:a"] as { tabs: unknown[]; tabMru: number[] };
  const chat = { id: 99, title: "Coordinator", kind: "preview", cold: true, url: "tyller://Coordinator" };
  publish({ ...store(), "space:a": { ...old, activeTabId: 99, tabMru: [99, ...old.tabMru], tabs: [...old.tabs, chat] } });
  fireEvent.click(await view.findByLabelText("Chat settings"));
  fireEvent.click(await view.findByText("Terminal mode"));
}

async function mount() {
  const view = render(() => <App tabs={fakeTabs} />);
  await Promise.resolve();
  flush();
  return view;
}

it("updates the Agents entries and closes the phone panel live in /app", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("max-width"),
    media: query,
    addEventListener() {},
    removeEventListener() {},
  }));
  const update = (enabled: boolean, revision: number) =>
    publish({
      workspace: {
        activeId: "a",
        stamp,
        spaces: [
          space("a", "Project", { enabled, revision, activationEpoch: 1 }),
          space("b", "Other", { enabled: true, revision: 1, activationEpoch: 1 }),
        ],
      },
      "space:a": { activeTabId: null, tabMru: [], tabs: [] },
      "workers:a": { activationEpoch: 1, revision: 1, waiting: 1 },
    });
  helpers.worker = (request) =>
    request.action.kind === "waiting" ? { waiting: 1 } : { runs: [] };
  update(false, 1);
  const view = await mount();
  const header = () =>
    view.container.querySelector('button[title="Open Coordinator"]');
  const rail = () =>
    view.container.querySelector('button[title="Terminals"][aria-pressed]');
  expect(header()).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Toggle sidebar" }));
  await view.findByRole("dialog", { name: "Sidebar" });
  expect(rail()).toBeNull();
  update(true, 2);
  expect(rail()).toBeTruthy();
  update(false, 3);
  expect(rail()).toBeNull();
  fireEvent.keyDown(window, { key: "Escape" });
  flush();

  update(true, 4);
  const button = await view.findByRole("button", { name: /Open Coordinator.*1 decision waiting/ });
  await vi.dynamicImportSettled();
  fireEvent.click(button);
  expect(commands.workspaceCommand).toHaveBeenCalledWith({
    kind: "openTab", spaceId: "a", activate: true, tab: { kind: "preview", url: "tyller://Coordinator" },
  });
  expect(view.queryByRole("complementary", { name: "Tasks" })).toBeNull();
  togglePanel();
  await view.findByRole("complementary", { name: "Tasks" });
  update(false, 5);
  expect(header()).toBeTruthy();
  expect(view.queryByRole("complementary", { name: "Tasks" })).toBeNull();
});

it("starts a coordinator from the launcher in /app while orchestration is off", async () => {
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: false,
          revision: 2,
          activationEpoch: 1,
        }),
      ],
    },
    "space:a": { activeTabId: 1, tabMru: [1], tabs: [tab(1, 11)] },
    settings: { ...hostDefaults, welcomeSeen: true },
  });
  let enabled = false;
  vi.mocked(commands.workspaceCommand).mockImplementation((async (cmd: any) => {
    if (cmd?.kind === "setOrchestration" && !enabled) {
      enabled = true;
      publish({
        ...store(),
        workspace: {
          activeId: "a",
          stamp,
          spaces: [
            space("a", "Project", {
              enabled: true,
              revision: 3,
              activationEpoch: 2,
            }),
          ],
        },
      });
    }
    return null;
  }) as never);
  const requested: any[] = [];
  helpers.worker = (request) => {
    const action = request.action;
    if (action.kind === "list")
      return { runs: [], canStart: true, canManage: true };
    if (action.kind === "startCoordinator") {
      requested.push(request);
      return { runs: [], tabId: 7 };
    }
    return { runs: [] };
  };
  const view = await mount();
  fireEvent.click(await view.findByRole("button", { name: "New tab" }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Launch terminal agent" }));
  const box = (await screen.findByRole("checkbox", {
    name: "Let this terminal coordinate workers",
  })) as HTMLInputElement;
  fireEvent.click(box);
  flush();
  fireEvent.submit(box.closest("form") as HTMLFormElement);
  await vi.waitFor(() => expect(requested).toHaveLength(1));
  expect(commands.workspaceCommand).toHaveBeenCalledWith({
    kind: "setOrchestration",
    spaceId: "a",
    enabled: true,
    expectedRevision: 2,
    activationEpoch: 1,
  });
  expect(requested[0]).toMatchObject({
    spaceId: "a",
    bootId: "boot",
    activationEpoch: 2,
    action: { kind: "startCoordinator", provider: "claude", command: "claude" },
  });
});

it("shows Let this terminal coordinate workers in the launcher on first opening when orchestration is on", async () => {
  const listKinds: string[] = [];
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 2,
          activationEpoch: 1,
        }),
      ],
    },
    "space:a": { activeTabId: 1, tabMru: [1], tabs: [tab(1, 11)] },
    settings: { ...hostDefaults, welcomeSeen: true },
  });
  helpers.worker = (request) => {
    if (request.action.kind === "list") {
      listKinds.push(request.action.kind);
      return { runs: [], canStart: true, canManage: true };
    }
    return { runs: [] };
  };
  const view = await mount();
  fireEvent.click(await view.findByRole("button", { name: "New tab" }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Launch terminal agent" }));
  expect(
    await screen.findByRole("checkbox", { name: "Let this terminal coordinate workers" }),
  ).toBeTruthy();
  expect(listKinds.length).toBeGreaterThan(0);
});

it("offers no adopt button for a split tab when the host names no pane", async () => {
  const splitTab = {
    id: 5,
    kind: "terminal",
    title: "docs",
    activeLeafId: 12,
    blocks: false,
    private: false,
    cold: false,
    cwd: "/work",
    tree: {
      kind: "split",
      id: 40,
      dir: "row",
      ratios: [0.5, 0.5],
      children: [
        {
          kind: "leaf",
          id: 11,
          slotId: null,
          cwd: "/work",
          session: { agent: "claude", sessionId: "saved" },
        },
        { kind: "leaf", id: 12, slotId: null, cwd: "/work" },
      ],
    },
  };
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 4,
          activationEpoch: 5,
        }),
      ],
    },
    "space:a": { activeTabId: 5, tabMru: [5], tabs: [splitTab] },
  });
  helpers.tabs = [
    {
      id: 5,
      title: "docs",
      kind: "terminal",
      spaceId: "a",
      window: "remote-1",
      agent: { kind: "claude", state: "idle" },
      panes: [
        { leafId: 11, ptyId: 42, active: false },
        { leafId: 12, ptyId: 43, active: true },
      ],
    },
  ];
  const bound: unknown[] = [];
  helpers.worker = (request) => {
    const action = request.action;
    if (action.kind === "list")
      return { runs: [], canStart: true, canManage: true };
    if (action.kind === "bindCoordinator") {
      bound.push(request);
      return { runs: [], tabId: 5, startText: "use tyller agents" };
    }
    return { runs: [] };
  };
  const view = await mount();
  await openControls(view);
  await view.findByRole("button", { name: "Start terminal coordinator" });
  expect(view.queryByRole("button", { name: "Let it use workers" })).toBeNull();
  expect(bound).toEqual([]);
});

it("adopts an agent in an inactive split pane and pastes into its pane without Enter", async () => {
  const splitTab = {
    id: 5,
    kind: "terminal",
    title: "docs",
    activeLeafId: 12,
    blocks: false,
    private: false,
    cold: false,
    cwd: "/work",
    tree: {
      kind: "split",
      id: 40,
      dir: "row",
      ratios: [0.5, 0.5],
      children: [
        { kind: "leaf", id: 11, slotId: null, cwd: "/work" },
        { kind: "leaf", id: 12, slotId: null, cwd: "/work" },
      ],
    },
  };
  const spaceView = {
    activeTabId: 5,
    tabMru: [5],
    tabs: [splitTab],
  };
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 4,
          activationEpoch: 5,
        }),
      ],
    },
    "space:a": spaceView,
  });
  helpers.tabs = [
    {
      id: 5,
      title: "docs",
      kind: "terminal",
      spaceId: "a",
      window: "remote-1",
      agent: { kind: "claude", state: "idle", pane: 11 },
      panes: [
        { leafId: 1, ptyId: 42, active: false },
        { leafId: 2, ptyId: 43, active: true },
      ],
    },
  ];
  registerRemotePty(11, { ptyId: 42, documentNonce: "n", session: "s" });
  setRemotePtyModel(11, { mode: (m: number) => m === 2004 } as never);
  vi.mocked(commands.workspacePane).mockImplementationOnce((async (
    tabId: number,
    action: { kind: string; leafId?: number },
  ) => {
    if (tabId === 5 && action.kind === "focus" && action.leafId === 11) {
      publish({
        ...store(),
        "space:a": { ...spaceView, tabs: [{ ...splitTab, activeLeafId: 11 }] },
      });
    }
    return null;
  }) as never);
  const bound: any[] = [];
  helpers.worker = (request) => {
    const action = request.action;
    if (action.kind === "list") {
      return {
        runs: [],
        canStart: true,
        canManage: true,
        lastProvider: "claude",
      };
    }
    if (action.kind === "bindCoordinator") {
      bound.push(request);
      return {
        runs: [],
        tabId: 5,
        startText: "use tyller agents",
      };
    }
    return { runs: [] };
  };
  const view = await mount();
  await openControls(view);
  const adopt = await view.findByRole("button", {
    name: "Let it use workers",
  });
  fireEvent.click(adopt);
  await vi.waitFor(() => expect(helpers.sendInput).toHaveBeenCalled());
  expect(bound[0]).toMatchObject({
    spaceId: "a",
    activationEpoch: 5,
    action: { kind: "bindCoordinator", pane: 11, enable: true },
  });
  expect(commands.workspacePane).toHaveBeenCalledWith(5, {
    kind: "focus",
    leafId: 11,
  });
  const [ptyId, bytes] = helpers.sendInput.mock.calls[0] as [
    number,
    Uint8Array,
  ];
  expect(ptyId).toBe(42);
  expect(new TextDecoder().decode(bytes)).toBe(
    "\x1b[200~use tyller agents\x1b[201~",
  );
  expect(helpers.focusTab).toHaveBeenCalledWith(5);
});

it("sends nothing from adopt when bracketed paste is off in /app", async () => {
  vi.useFakeTimers();
  const { toastEntries } = await import("@/ui/toast");
  const singleTab = {
    id: 6,
    kind: "terminal",
    title: "shell",
    activeLeafId: 21,
    blocks: false,
    private: false,
    cold: false,
    cwd: "/work",
    tree: { kind: "leaf", id: 21, slotId: null, cwd: "/work" },
  };
  const spaceView = { activeTabId: 6, tabMru: [6], tabs: [singleTab] };
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 4,
          activationEpoch: 5,
        }),
      ],
    },
    "space:a": spaceView,
  });
  helpers.tabs = [
    {
      id: 6,
      title: "shell",
      kind: "terminal",
      spaceId: "a",
      window: "remote-1",
      agent: { kind: "claude", state: "idle", pane: 21 },
      panes: [{ leafId: 21, ptyId: 52, active: true }],
    },
  ];
  helpers.focusTab.mockImplementation((id) => {
    if (id === 6) publish({ ...store(), "space:a": spaceView });
  });
  registerRemotePty(21, { ptyId: 52, documentNonce: "n", session: "s" });
  setRemotePtyModel(21, { mode: () => false } as never);
  helpers.worker = (request) => {
    if (request.action.kind === "list")
      return { runs: [], canStart: true, canManage: true };
    if (request.action.kind === "bindCoordinator")
      return { runs: [], tabId: 6, startText: "line1\nline2" };
    return { runs: [] };
  };
  const view = await mount();
  await openControls(view);
  const adopt = await view.findByRole("button", { name: "Let it use workers" });
  fireEvent.click(adopt);
  await vi.advanceTimersByTimeAsync(3100);
  expect(helpers.sendInput).not.toHaveBeenCalled();
  expect(toastEntries()[0]?.notification.title).toBe(
    "This terminal is not ready for text.",
  );
  vi.useRealTimers();
});

it("shows the approval bar in another tab of the Space and in another Space, with the Space name", async () => {
  const proposals = [
    {
      id: "p1",
      member: {
        provider: "claude",
        tabName: "backend",
        title: "Fix CSV",
        brief: "Only src",
        command: "claude",
      },
    },
  ];
  const at = (id: string) => ({
    activeId: id,
    stamp,
    spaces: [
      space("a", "Project", {
        enabled: true,
        revision: 2,
        activationEpoch: 1,
      }),
      space("b", "Beta", {
        enabled: true,
        revision: 2,
        activationEpoch: 1,
      }),
    ],
  });
  publish({
    workspace: at("a"),
    "space:a": { activeTabId: 2, tabMru: [2, 1], tabs: [tab(1, 1), tab(2, 2)] },
    "space:b": { activeTabId: null, tabMru: [], tabs: [] },
    "workers:a": { activationEpoch: 1, revision: 1, waiting: 1 },
    "workers:b": { activationEpoch: 1, revision: 1, waiting: 0 },
  });
  const declined: unknown[] = [];
  helpers.worker = (request) => {
    const action = request.action;
    if (action.kind === "declineProposals") {
      declined.push({ spaceId: request.spaceId, ids: action.ids });
      proposals.length = 0;
      return { runs: [] };
    }
    if (action.kind === "list") {
      if (request.spaceId === "a") {
        return {
          runs: [],
          canStart: true,
          canManage: true,
          canAllow: true,
          approval: "ask",
          canSetApproval: true,
          coordinatorState: { state: "running", name: "coordinator" },
          proposals,
        };
      }
      return { runs: [], canStart: true, canManage: true };
    }
    return { runs: [] };
  };
  const view = await mount();
  await view.findByText("coordinator wants 1 worker");
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  expect(
    view.getByText(/only in Project\. Ends with this coordinator\./),
  ).toBeTruthy();

  expect(view.queryByText("In Space Project")).toBeNull();

  // A reloaded page often shows another Space; the question must not hide there.
  publish({ ...store, workspace: at("b") });
  await view.findByText("In Space Project");
  expect(view.getByText("coordinator wants 1 worker")).toBeTruthy();
  // A task that needs the person is counted as well, but the bar has nothing
  // to ask for it: it must not hide the question of the other Space.
  publish({
    ...store,
    workspace: at("b"),
    "workers:b": { activationEpoch: 1, revision: 2, waiting: 1 },
  });
  await new Promise((done) => setTimeout(done, 50));
  flush();
  expect(view.queryByText("In Space Project")).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Decline" }));
  await vi.waitFor(() =>
    expect(declined).toEqual([{ spaceId: "a", ids: ["p1"] }]),
  );

  publish({
    ...store,
    workspace: at("b"),
    "workers:a": { activationEpoch: 1, revision: 2, waiting: 0 },
  });
  await vi.waitFor(() =>
    expect(view.queryByRole("region", { name: "Approval" })).toBeNull(),
  );
});

it("approving from /app at 390 px sends the group once", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("max-width"),
    media: query,
    addEventListener() {},
    removeEventListener() {},
  }));
  const shown = [
    {
      provider: "claude",
      tabName: "backend",
      title: "Fix CSV",
      brief: "Only src",
      command: "claude",
    },
    {
      provider: "codex",
      tabName: "tests",
      title: "Add tests",
      brief: "Only tests",
      command: "codex",
    },
  ];
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 2,
          activationEpoch: 1,
        }),
      ],
    },
    "space:a": { activeTabId: 1, tabMru: [1], tabs: [tab(1, 11)] },
    "workers:a": { activationEpoch: 1, revision: 2, waiting: 2 },
  });
  const kinds: string[] = [];
  helpers.worker = (request) => {
    const action = request.action;
    kinds.push(action.kind);
    if (action.kind === "list") {
      return {
        runs: [],
        canStart: true,
        canManage: true,
        coordinatorState: { state: "running", name: "coordinator" },
        proposals: shown.map((member, index) => ({
          id: `p${index + 1}`,
          member,
        })),
      };
    }
    if (action.kind === "claimProposals") {
      return { runs: [], members: shown };
    }
    if (action.kind === "reserve") {
      return {
        runs: [],
        approvalId: "ticket",
        briefs: shown.map((m) => m.brief),
        members: shown,
      };
    }
    if (action.kind === "approve") return { runs: [] };
    return { runs: [] };
  };
  const view = await mount();
  const approve = await view.findByRole("button", { name: "Approve 2" });
  fireEvent.click(approve);
  await vi.waitFor(() => expect(kinds).toContain("approve"));
  expect(kinds.filter((kind) => kind === "approve")).toHaveLength(1);
});

it.each([
  ["390 px", (query: string) => query.includes("max-width"), true],
  ["1000 px", () => false, true],
  ["1440 px", (query: string) => query.includes("1100"), false],
] as const)(
  "keeps one approval bar in reach with the panel open at %s",
  async (_name, matches, inPanel) => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: matches(query),
      media: query,
      addEventListener() {},
      removeEventListener() {},
    }));
    barWorld(1);
    helpers.worker = (request) =>
      request.action.kind === "list"
        ? {
            runs: [],
            canStart: true,
            canManage: true,
            coordinatorState: { state: "running", name: "coordinator" },
            tasks: [
              {
                id: 1,
                title: "Fix CSV",
                status: "needs_you",
                reason: "approval",
                revision: 1,
              },
            ],
            proposals: [{ id: "p1", member: { ...barMember, task: 1 } }],
          }
        : { runs: [] };
    const view = await mount();
    const bar = await view.findByRole("region", { name: "Approval" });
    togglePanel();
    const frame = await vi.waitFor(() => {
      const found = view.container.querySelector("[data-panel-frame]");
      expect(found).toBeTruthy();
      return found!;
    });
    await view.findByText(
      inPanel
        ? "Approve the worker backend in the bar below."
        : "Approve the worker backend in the bar below the terminal.",
    );
    expect(view.getAllByRole("region", { name: "Approval" })).toEqual([bar]);
    expect(frame.contains(bar)).toBe(inPanel);
    togglePanel();
    await vi.waitFor(() =>
      expect(view.container.querySelector("[data-panel-frame]")).toBeNull(),
    );
    expect(view.getAllByRole("region", { name: "Approval" })).toEqual([bar]);
    expect(view.container.contains(bar)).toBe(true);
  },
);

it.each([
  ["390 px", (query: string) => query.includes("max-width"), false],
  ["1440 px", (query: string) => query.includes("1100"), true],
] as const)(
  "Open tab in the panel shows the tab at %s",
  async (_name, matches, stays) => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: matches(query),
      media: query,
      addEventListener() {},
      removeEventListener() {},
    }));
    barWorld(0);
    const run = { runId: "r1", tabName: "backend", status: "running", tabId: 1 };
    helpers.worker = () => ({
      runs: [{ ...run, revision: 1 }],
      canStart: true,
      canManage: true,
      coordinatorState: { state: "running", name: "coordinator", tabId: 1 },
      tasks: [
        { id: 1, title: "Fix CSV", status: "in_progress", revision: 1, runs: ["r1"] },
      ],
    });
    const view = await mount();
    const frame = () => view.container.querySelector("[data-panel-frame]");
    const ways = {
      menu: async () => {
        fireEvent.click(await view.findByRole("button", { name: "More: Fix CSV" }));
        fireEvent.click(await screen.findByRole("menuitem", { name: "Open tab" }));
      },
    };
    for (const [name, openTab] of Object.entries(ways)) {
      if (!frame()) togglePanel();
      await openTab();
      flush();
      if (stays) expect(frame(), name).toBeTruthy();
      else await vi.waitFor(() => expect(frame(), name).toBeNull());
    }
  },
);

it.each([
  ["390 px", (query: string) => query.includes("max-width")],
  ["1440 px", (query: string) => query.includes("1100")],
] as const)(
  "Copy & open tab gives the keyboard to a terminal already on screen at %s",
  async (_name, matches) => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: matches(query),
      media: query,
      addEventListener() {},
      removeEventListener() {},
    }));
    barWorld(0);
    helpers.worker = () => ({
      runs: [
        {
          runId: "r1",
          tabName: "helper",
          status: "waiting_paste",
          brief: "Do the thing",
          tabId: 1,
          revision: 1,
        },
      ],
      canStart: true,
      canManage: true,
      tasks: [
        { id: 1, title: "Fix CSV", status: "needs_you", reason: "brief", revision: 1, runs: ["r1"] },
      ],
    });
    const view = await mount();
    const leaf = document.createElement("textarea");
    document.body.append(leaf);
    const { setRemotePtyFocus } = await import("@/web/terminal/remoteFileDrop");
    for (const id of [1, 10, 11]) setRemotePtyFocus(id, () => leaf.focus());
    if (!view.container.querySelector("[data-panel-frame]"))
      togglePanel();
    fireEvent.click(await view.findByRole("button", { name: "Copy & open tab" }));
    await vi.waitFor(() => expect(document.activeElement).toBe(leaf));
    expect(helpers.sendInput).not.toHaveBeenCalled();
    leaf.remove();
  },
);

it.each([
  [
    "answers",
    async () => ({ runs: [], canManage: false, canStart: false, added: {} }),
  ],
  [
    "refuses",
    () => Promise.reject(new Error("View permission is missing")),
  ],
])("a device without manage sees the reason and cannot start when the host %s", async (name, list) => {
  helpers.worker = list;
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space(
          "a",
          "Project",
          { enabled: true, revision: 1, activationEpoch: 1 },
          false,
        ),
      ],
    },
    "space:a": { activeTabId: null, tabMru: [], tabs: [] },
  });
  const view = await mount();
  await openControls(view);
  expect(
    await view.findByText(
      name === "refuses"
        ? "That did not work. Try again."
        : "You need permission to manage this Space to start a terminal coordinator.",
    ),
  ).toBeTruthy();
  expect(view.queryByRole("button", { name: "Start terminal coordinator" })).toBeNull();
});

it("puts the panel in a 360 px column from 1100 px, one panel at a time, and restores focus", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("1100"),
    media: query,
    addEventListener() {},
    removeEventListener() {},
  }));
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 1,
          activationEpoch: 1,
        }),
      ],
    },
    "space:a": { activeTabId: null, tabMru: [], tabs: [] },
  });
  helpers.worker = (request) => {
    if (request.action.kind === "list") {
      return { runs: [], canStart: true, canManage: true };
    }
    return { runs: [] };
  };
  const view = await mount();
  const agents = headerAgents(view);
  agents.focus();
  togglePanel();
  const column = await vi.waitFor(() => {
    const found = view.container.querySelector('[data-panel-frame="column"]');
    expect(found).toBeTruthy();
    return found!;
  });
  expect(column.className).toContain("w-[360px]");
  await view.findByRole("complementary", { name: "Tasks" });

  const usage = view.getByRole("button", { name: "Usage" });
  fireEvent.click(usage);
  await vi.waitFor(() =>
    expect(view.queryByRole("complementary", { name: "Tasks" })).toBeNull(),
  );
  expect(await view.findByRole("heading", { name: "Usage" })).toBeTruthy();
  togglePanel();
  const close = await view.findByRole("button", { name: "Close" });
  fireEvent.click(close);
  await Promise.resolve();
  await Promise.resolve();
  expect(document.activeElement).toBe(headerAgents(view));
});

it("shows the panel full width in drawer mode below 1100 px", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("max-width"),
    media: query,
    addEventListener() {},
    removeEventListener() {},
  }));
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 1,
          activationEpoch: 1,
        }),
      ],
    },
    "space:a": { activeTabId: null, tabMru: [], tabs: [] },
  });
  helpers.worker = (request) => {
    if (request.action.kind === "list") {
      return { runs: [], canStart: true, canManage: true };
    }
    return { runs: [] };
  };
  const view = await mount();
  togglePanel();
  const frame = await vi.waitFor(() => {
    const found = view.container.querySelector('[data-panel-frame="full"]');
    expect(found).toBeTruthy();
    return found!;
  });
  expect(frame.className).toContain("w-full");
});

const barMember = {
  provider: "claude",
  tabName: "backend",
  title: "Fix CSV",
  brief: "Only src",
  command: "claude",
};

function barWorld(waiting: number) {
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 2,
          activationEpoch: 1,
        }),
      ],
    },
    "space:a": { activeTabId: 1, tabMru: [1], tabs: [tab(1, 11)] },
    "workers:a": { activationEpoch: 1, revision: 1, waiting },
  });
}

it("keeps the approval bar while waiting falls to 0 on claim in /app", async () => {
  barWorld(1);
  const kinds: string[] = [];
  helpers.worker = (request) => {
    const action = request.action;
    kinds.push(action.kind);
    if (action.kind === "list")
      return {
        runs: [],
        canStart: true,
        canManage: true,
        coordinatorState: { state: "running", name: "coordinator" },
        proposals: [{ id: "p1", member: barMember }],
      };
    if (action.kind === "claimProposals") {
      publish({
        ...store(),
        "workers:a": { activationEpoch: 1, revision: 2, waiting: 0 },
      });
      return { runs: [], members: [barMember] };
    }
    if (action.kind === "reserve")
      return { runs: [], approvalId: "ticket", members: [barMember] };
    return { runs: [] };
  };
  const view = await mount();
  await vi.dynamicImportSettled();
  fireEvent.click(await view.findByRole("button", { name: "Approve 1" }));
  await vi.waitFor(() => expect(kinds).toContain("approve"));
  expect(kinds.filter((kind) => kind !== "list" && kind !== "waiting")).toEqual(
    ["claimProposals", "reserve", "approve"],
  );
  expect(kinds).not.toContain("cancel");
  await vi.waitFor(() =>
    expect(view.queryByText("coordinator wants 1 worker")).toBeNull(),
  );
});

it("keeps an approval error readable when waiting is 0 in /app", async () => {
  barWorld(1);
  helpers.worker = (request) => {
    const action = request.action;
    if (action.kind === "list")
      return {
        runs: [],
        canStart: true,
        canManage: true,
        coordinatorState: { state: "running", name: "coordinator" },
        proposals: [{ id: "p1", member: barMember }],
      };
    if (action.kind === "claimProposals") {
      publish({
        ...store(),
        "workers:a": { activationEpoch: 1, revision: 2, waiting: 0 },
      });
      return { runs: [], members: [barMember] };
    }
    if (action.kind === "reserve") throw new Error("limit_reached");
    return { runs: [] };
  };
  const view = await mount();
  await vi.dynamicImportSettled();
  fireEvent.click(await view.findByRole("button", { name: "Approve 1" }));
  const alert = await view.findByRole("alert");
  expect(alert.textContent).toContain(
    "Four workers are already open",
  );
  expect(view.getByText("coordinator wants 1 worker")).toBeTruthy();
});

const enabledSpace = () =>
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space("a", "Project", {
          enabled: true,
          revision: 2,
          activationEpoch: 1,
        }),
      ],
    },
    "space:a": { activeTabId: null, tabMru: [], tabs: [] },
  });

it("shows the options the host adds when agents are on", async () => {
  enabledSpace();
  helpers.worker = (request) =>
    request.action.kind === "list"
      ? {
          runs: [],
          canStart: true,
          canManage: true,
          added: { claude: "--dangerously-skip-permissions" },
        }
      : undefined;
  const view = await mount();
  await openControls(view);
  expect(
    (await view.findByText("claude --dangerously-skip-permissions")).tagName,
  ).toBe("CODE");
});

it("names no command when the host may not tell its options", async () => {
  enabledSpace();
  helpers.worker = () => Promise.reject(new Error("View permission is missing"));
  const view = await mount();
  await openControls(view);
  await view.findByText("That did not work. Try again.");
  expect(view.queryByText(/Runs:/)).toBeNull();
});

it("keeps the open panel when the host sends the same Space again", async () => {
  const again = () =>
    publish({
      workspace: {
        activeId: "a",
        stamp: { ...stamp },
        spaces: [space("a", "Project", { enabled: true, revision: 1, activationEpoch: 1 })],
      },
      "space:a": { activeTabId: null, tabMru: [], tabs: [] },
    });
  again();
  let lists = 0;
  helpers.worker = (request) => {
    if (request.action.kind === "list") lists += 1;
    return { runs: [], canStart: true, canManage: true };
  };
  const view = await mount();
  togglePanel();
  await view.findByText("Open Coordinator", { selector: "button" });
  const panel = view.getByRole("complementary", { name: "Tasks" });
  const initialLists = lists;
  // Every topic a panel subscribes to makes the host send all topics again.
  for (let n = 0; n < 3; n += 1) again();
  await vi.dynamicImportSettled();
  flush();
  expect(view.getByRole("complementary", { name: "Tasks" })).toBe(panel);
  expect(lists).toBe(initialLists);
});

it("focuses the restored Coordinator in its own Space without opening a duplicate", async () => {
  enabledSpace();
  const chat = { id: 99, title: "Coordinator", kind: "preview", cold: true, url: "tyller://Coordinator" };
  publish({ ...store(), "space:a": { activeTabId: 1, tabMru: [1, 99], tabs: [tab(1, 11), chat] } });
  const view = await mount();
  fireEvent.click(headerAgents(view));
  expect(helpers.focusTab).toHaveBeenCalledWith(99);
  expect(commands.workspaceCommand).not.toHaveBeenCalledWith(expect.objectContaining({kind: "openTab"}));
});

it("coalesces opens and refocuses the active composer without a panel", async () => {
  enabledSpace();
  vi.mocked(commands.workspaceCommand).mockResolvedValue(99);
  const view = await mount();
  fireEvent.click(headerAgents(view));
  await Promise.resolve();
  fireEvent.keyDown(document.body, { key: "y", ctrlKey: true, shiftKey: true });
  const requests = () => vi.mocked(commands.workspaceCommand).mock.calls.filter(([c]) => c.kind === "openTab");
  expect(requests()).toHaveLength(1);
  const chat = { id: 99, title: "Coordinator", kind: "preview", cold: false, url: "tyller://Coordinator" };
  publish({ ...store(), "space:a": { activeTabId: 99, tabMru: [99], tabs: [chat] } });
  await view.findByLabelText("Chat settings");
  const composer = await view.findByLabelText("Message coordinator", {}, { timeout: 1500 });
  await vi.waitFor(() => expect(document.activeElement === composer).toBe(true));
  headerAgents(view).focus();
  fireEvent.click(headerAgents(view));
  await vi.waitFor(() => expect(document.activeElement === composer).toBe(true));
  expect(view.container.querySelector("[data-panel-frame]")).toBeNull();
  expect(headerAgents(view).getAttribute("aria-current")).toBe("page");
  fireEvent.click(view.getByText("Tasks"));
  await view.findByRole("complementary", { name: "Tasks" });
  expect(view.queryByText("Open Coordinator", { selector: "button" })).toBeNull();
  fireEvent.click(headerAgents(view));
  expect(requests()).toHaveLength(1);
  enabledSpace();
  fireEvent.click(headerAgents(view));
  expect(requests()).toHaveLength(2);
});

it("opens a fresh Space without requesting workers or enabling permissions", async () => {
  const fresh = { id: "a", name: "Atlas", root: "/work", env: { kind: "local" } };
  publish({ workspace: { activeId: "a", stamp, spaces: [fresh] },
    "space:a": { activeTabId: null, tabs: [], tabMru: [] } });
  const workers = vi.fn();
  helpers.worker = workers;
  helpers.invoke.mockImplementation(async (cmd, args) => {
    if (cmd === "coordinator_chat") return coordinatorReply();
    if (cmd === "orchestration_workers") return workers(args.request);
  });
  const view = await mount();
  fireEvent.click(headerAgents(view));
  const tab = { id: 99, title: "Coordinator", kind: "preview", url: "tyller://Coordinator", cold: false };
  publish({ ...store(), "space:a": { activeTabId: 99, tabs: [tab], tabMru: [99] } });
  await view.findByText("What should we work on?");
  expect(view.getByText("Codex · CLI default")).toBeTruthy();
  expect(view.queryByText("Allow workers")).toBeNull();
  expect(view.queryByText("Tasks")).toBeNull();
  expect(workers).not.toHaveBeenCalled();
  expect(commands.workspaceCommand).not.toHaveBeenCalledWith(expect.objectContaining({ kind: "setOrchestration" }));
});
