// @vitest-environment jsdom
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
  const button = [...view.getAllByRole("button")].find(
    (item) =>
      item.hasAttribute("aria-expanded") &&
      (item.textContent ?? "").includes("Agents"),
  );
  if (!button) throw new Error("No Agents header button");
  return button;
}

async function mount() {
  const view = render(() => <App tabs={fakeTabs} />);
  await Promise.resolve();
  flush();
  return view;
}

it("starts a coordinator from off in /app, waiting for the new epoch and focusing the tab", async () => {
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
    "space:a": { activeTabId: null, tabMru: [], tabs: [] },
  });
  let enabled = false;
  vi.mocked(commands.workspaceCommand).mockImplementation((async (cmd: any) => {
    if (cmd?.kind === "setOrchestration" && !enabled) {
      enabled = true;
      publish({
        ...store,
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
    if (action.kind === "list") {
      return { runs: [], canStart: true, canManage: true };
    }
    if (action.kind === "startCoordinator") {
      requested.push(request);
      return { runs: [], tabId: 7 };
    }
    return { runs: [] };
  };
  const view = await mount();
  // The Agents button is there while orchestration is off.
  const agents = headerAgents(view);
  fireEvent.click(agents);
  const start = await view.findByRole("button", { name: "Start" });
  fireEvent.click(start);
  fireEvent.click(start);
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
    action: {
      kind: "startCoordinator",
      provider: "claude",
      command: "claude",
      resume: false,
    },
  });
  expect(requested[0].action.requestId).toEqual(expect.any(String));
  await vi.waitFor(() => expect(helpers.focusTab).toHaveBeenCalledWith(7));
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
  fireEvent.click(await screen.findByRole("menuitem", { name: "Agents" }));
  const box = (await screen.findByRole("checkbox", {
    name: "Can start workers",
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

it("shows Can start workers in the launcher on first opening when orchestration is on", async () => {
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
  fireEvent.click(await screen.findByRole("menuitem", { name: "Agents" }));
  expect(
    await screen.findByRole("checkbox", { name: "Can start workers" }),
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
  fireEvent.click(headerAgents(view));
  await view.findByRole("button", { name: "Start" });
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
  fireEvent.click(headerAgents(view));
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
  fireEvent.click(headerAgents(view));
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
    fireEvent.click(headerAgents(view));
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
    fireEvent.click(headerAgents(view));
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
      coordinator: async () =>
        fireEvent.click(await view.findByRole("button", { name: "Open tab" })),
      menu: async () => {
        fireEvent.click(await view.findByRole("button", { name: "More: Fix CSV" }));
        fireEvent.click(await screen.findByRole("menuitem", { name: "Open tab" }));
      },
    };
    for (const [name, openTab] of Object.entries(ways)) {
      if (!frame()) fireEvent.click(headerAgents(view));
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
      fireEvent.click(headerAgents(view));
    fireEvent.click(await view.findByRole("button", { name: "Copy & open tab" }));
    await vi.waitFor(() => expect(document.activeElement).toBe(leaf));
    expect(helpers.sendInput).not.toHaveBeenCalled();
    leaf.remove();
  },
);

// As `list_off` of the host answers while agents are off, and as it refuses without the right to view.
it.each([
  [
    "answers",
    async () => ({ runs: [], canManage: false, canStart: false, added: {} }),
  ],
  [
    "refuses",
    () => Promise.reject(new Error("View permission is missing")),
  ],
])("a device without manage sees the reason and cannot start when the host %s", async (_name, list) => {
  helpers.worker = list;
  publish({
    workspace: {
      activeId: "a",
      stamp,
      spaces: [
        space(
          "a",
          "Project",
          { enabled: false, revision: 0, activationEpoch: 0 },
          false,
        ),
      ],
    },
    "space:a": { activeTabId: null, tabMru: [], tabs: [] },
  });
  const view = await mount();
  fireEvent.click(headerAgents(view));
  expect(
    await view.findByText(
      "You need permission to manage this Space to start a coordinator.",
    ),
  ).toBeTruthy();
  expect(view.queryByRole("button", { name: "Start" })).toBeNull();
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
          enabled: false,
          revision: 0,
          activationEpoch: 0,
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
  fireEvent.click(agents);
  const column = await vi.waitFor(() => {
    const found = view.container.querySelector('[data-panel-frame="column"]');
    expect(found).toBeTruthy();
    return found!;
  });
  expect(column.className).toContain("w-[360px]");
  await view.findByRole("complementary", { name: "Agents" });

  const usage = view.getByRole("button", { name: "Usage" });
  fireEvent.click(usage);
  await vi.waitFor(() =>
    expect(view.queryByRole("complementary", { name: "Agents" })).toBeNull(),
  );
  expect(await view.findByRole("heading", { name: "Usage" })).toBeTruthy();
  fireEvent.click(headerAgents(view));
  const close = await view.findByRole("button", { name: "Close" });
  fireEvent.click(close);
  await Promise.resolve();
  await Promise.resolve();
  expect(document.activeElement).toBe(headerAgents(view));
});

it("shows the error when switching on fails and leaves the Space as it is", async () => {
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
    "space:a": { activeTabId: null, tabMru: [], tabs: [] },
  });
  vi.mocked(commands.workspaceCommand).mockRejectedValueOnce(
    "stale_context" as never,
  );
  helpers.worker = (request) => {
    if (request.action.kind === "list")
      return { runs: [], canStart: true, canManage: true };
    return { runs: [] };
  };
  const view = await mount();
  fireEvent.click(headerAgents(view));
  const start = await view.findByRole("button", { name: "Start" });
  fireEvent.click(start);
  expect((await view.findByRole("alert")).textContent).toContain(
    "This task changed meanwhile.",
  );
  expect(commands.workspaceCommand).toHaveBeenCalledTimes(1);
  expect(commands.workspaceCommand).toHaveBeenCalledWith({
    kind: "setOrchestration",
    spaceId: "a",
    enabled: true,
    expectedRevision: 2,
    activationEpoch: 1,
  });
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
          enabled: false,
          revision: 0,
          activationEpoch: 0,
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
  fireEvent.click(headerAgents(view));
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

const offSpace = () =>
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
    "space:a": { activeTabId: null, tabMru: [], tabs: [] },
  });

it("shows the options the host adds before agents are on", async () => {
  offSpace();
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
  fireEvent.click(headerAgents(view));
  expect(
    (await view.findByText("claude --dangerously-skip-permissions")).tagName,
  ).toBe("CODE");
});

it("names no command when the host may not tell its options", async () => {
  offSpace();
  helpers.worker = () => Promise.reject(new Error("View permission is missing"));
  const view = await mount();
  fireEvent.click(headerAgents(view));
  await view.findByRole("button", { name: "Start" });
  expect(view.queryByText(/Runs:/)).toBeNull();
});

it("keeps the open panel when the host sends the same Space again", async () => {
  const again = () =>
    publish({
      workspace: {
        activeId: "a",
        stamp: { ...stamp },
        spaces: [space("a", "Project")],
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
  fireEvent.click(headerAgents(view));
  await view.findByRole("button", { name: "Start" });
  const panel = view.getByRole("complementary", { name: "Agents" });
  // Every topic a panel subscribes to makes the host send all topics again.
  for (let n = 0; n < 3; n += 1) again();
  await vi.dynamicImportSettled();
  flush();
  expect(view.getByRole("complementary", { name: "Agents" })).toBe(panel);
  expect(lists).toBe(1);
});
