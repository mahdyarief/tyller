// @vitest-environment jsdom
import { App } from "@/app/App";
import { commands } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { toastEntries } from "@/ui/toast";
import { workspacePathOpen } from "@/web/remoteApi";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => true,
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
vi.mock("@/core/state", () => ({
  useTopic: vi.fn(),
  useStateStreamToken: () => () => "session",
}));
vi.mock("@/features/settings/appearance/themeEditBridge", () => ({
  installThemeEditing: vi.fn(),
}));
vi.mock("@/app/windowLifecycle", () => ({
  createWindowLifecycle: () => ({
    close: { pending: () => null, request: vi.fn(), cancel: vi.fn() },
  }),
}));

const explorer = vi.hoisted(() => ({
  canReplacePath: undefined as
    | ((path: string, env: unknown) => Promise<boolean>)
    | undefined,
}));
vi.mock("@/app/RepositoryViews", async (original) => {
  const actual = await original<typeof import("@/app/RepositoryViews")>();
  return {
    ...actual,
    FileExplorer: (props: {
      rootPath?: string | null;
      canReplacePath?: (path: string, env: unknown) => Promise<boolean>;
    }) => {
      explorer.canReplacePath = props.canReplacePath;
      return <div data-testid="explorer">{props.rootPath}</div>;
    },
  };
});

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

function mockTopics(options: {
  tabs: unknown[];
  activeTabId?: number;
  tabMru?: number[];
  settings?: Record<string, unknown>;
}) {
  vi.mocked(useTopic).mockImplementation(((name: string) => {
    if (name === "workspace")
      return {
        value: {
          activeId: "a",
          spaces: [
            { id: "a", name: "Project", root: "/work", env: { kind: "local" } },
          ],
        },
      };
    if (name === "space:a")
      return {
        value: {
          activeTabId: options.activeTabId ?? 1,
          tabMru: options.tabMru ?? [options.activeTabId ?? 1],
          tabs: options.tabs,
        },
      };
    if (name === "settings") return { value: options.settings ?? {} };
    return {};
  }) as never);
}

const terminal = (id = 1) => ({
  id,
  kind: "terminal",
  title: "shell",
  cwd: "/work",
  blocks: false,
  private: false,
  cold: false,
  tree: { kind: "leaf", id: id * 10, cwd: "/work" },
  activeLeafId: id * 10,
});

const registry = {
  terminal: () => null,
  editor: () => null,
  markdown: () => null,
};

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
      unobserve() {}
    },
  );
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
});

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  explorer.canReplacePath = undefined;
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

it("remote /app/ split shortcut opens a terminal in the folder of the card in use", async () => {
  mockTopics({ tabs: [terminal(7)], activeTabId: 7 });
  render(() => <App registry={registry} />);
  await vi.dynamicImportSettled();
  fireEvent.keyDown(window, {
    key: "d",
    ctrlKey: true,
    shiftKey: true,
  });
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenCalledWith({
      kind: "openTab",
      spaceId: "a",
      activate: false,
      tab: { kind: "terminal", cwd: "/work", blocks: false, private: false },
    }),
  );
  expect(commands.workspacePane).not.toHaveBeenCalled();
});

it("remote /app/ canReplace asks the host and blocks when open in another Space", async () => {
  mockTopics({
    tabs: [
      terminal(1),
      {
        id: 2,
        kind: "editor",
        title: "a.ts",
        path: "/work/src/a.ts",
        dirty: false,
        preview: false,
        overrideLanguage: null,
      },
      {
        id: 3,
        kind: "markdown",
        title: "readme.md",
        path: "/work/docs/readme.md",
      },
    ],
    activeTabId: 1,
  });
  render(() => <App registry={registry} />);
  await vi.dynamicImportSettled();
  await screen.findByTestId("explorer");
  const canReplace = explorer.canReplacePath;
  if (!canReplace) throw new Error("canReplacePath was not passed");
  vi.mocked(workspacePathOpen).mockResolvedValue({
    open: true,
    anotherSpace: false,
  });
  expect(await canReplace("/work/src/a.ts", { kind: "local" })).toBe(false);
  expect(workspacePathOpen).toHaveBeenCalledWith(
    { kind: "local" },
    "/work/src/a.ts",
  );
  vi.mocked(workspacePathOpen).mockResolvedValue({
    open: true,
    anotherSpace: true,
  });
  expect(await canReplace("/work/other.ts", { kind: "local" })).toBe(false);
  expect(
    toastEntries().some(
      (entry) =>
        entry.notification.title === "This file is open in another Space",
    ),
  ).toBe(true);
  vi.mocked(workspacePathOpen).mockResolvedValue({
    open: false,
    anotherSpace: false,
  });
  expect(await canReplace("/work/other.ts", { kind: "ssh", host: "box" })).toBe(
    true,
  );
  expect(workspacePathOpen).toHaveBeenLastCalledWith(
    { kind: "ssh", host: "box" },
    "/work/other.ts",
  );
});

it("remote /app/ canReplace blocks when the host cannot answer and says the check failed", async () => {
  mockTopics({ tabs: [terminal(1)], activeTabId: 1 });
  render(() => <App registry={registry} />);
  await vi.dynamicImportSettled();
  await screen.findByTestId("explorer");
  const canReplace = explorer.canReplacePath;
  if (!canReplace) throw new Error("canReplacePath was not passed");
  vi.mocked(workspacePathOpen).mockRejectedValue(new Error("host down"));
  expect(await canReplace("/work/other.ts", { kind: "local" })).toBe(false);
  expect(
    toastEntries().some(
      (entry) =>
        entry.notification.type === "error" &&
        String(entry.notification.description ?? "").includes("Host down."),
    ),
  ).toBe(true);
  const failure = toastEntries().find((entry) =>
    String(entry.notification.description ?? "").includes("Host down."),
  );
  expect(failure?.notification.title).toBe("Could not complete the action");
});

const coldSession = () => ({
  id: 1,
  kind: "terminal",
  title: "Fix login",
  cwd: "/work",
  blocks: false,
  private: false,
  cold: true,
  tree: {
    kind: "leaf",
    id: 11,
    cwd: "/work",
    ptyId: null,
    session: {
      agent: "codex",
      sessionId: "hist-1",
      title: "Fix login",
      cwd: "/work",
    },
  },
  activeLeafId: 11,
});

async function openResumePalette(terminalResumeAgents: boolean) {
  mockTopics({
    tabs: [coldSession()],
    activeTabId: 1,
    settings: { terminalResumeAgents },
  });
  vi.mocked(commands.paletteQuery).mockImplementation(
    async (_query, _scope, generation) => ({
      generation,
      rows: {
        mode: "commands",
        rows: ["terminal.resumeSessions"],
      },
    }),
  );
  render(() => <App registry={registry} />);
  await vi.dynamicImportSettled();
  fireEvent.click(screen.getByRole("button", { name: "Command palette" }));
  await vi.dynamicImportSettled();
  const resume = await screen.findByRole("option", {
    name: /Resume sessions/,
  });
  fireEvent.click(resume);
  await vi.dynamicImportSettled();
  await screen.findByRole("combobox", { name: "Search sessions to resume" });
}

it("remote /app/ resume palette shows history rows when the setting is on", async () => {
  await openResumePalette(true);
  const row = await screen.findByRole("option", { name: /Fix login/ });
  expect(row.textContent).toContain("History");
});

it("remote /app/ resume palette hides history rows when the setting is off", async () => {
  await openResumePalette(false);
  expect(await screen.findByText("No resumable history")).toBeTruthy();
  expect(screen.queryByRole("option", { name: /Fix login/ })).toBeNull();
});

it.each([
  [
    "the repository under review",
    { id: 2, kind: "review", title: "Review", repoRoot: "/work/repo" },
    "repo",
  ],
  [
    "the last terminal's folder for a tab without one",
    { id: 2, kind: "preview", title: "Preview", url: "http://localhost:1" },
    "work",
  ],
])("the status bar shows %s", async (_name, tab, folder) => {
  mockTopics({ tabs: [terminal(1), tab], activeTabId: 2, tabMru: [2, 1] });
  render(() => <App registry={registry} />);
  await vi.dynamicImportSettled();
  const crumbs = screen.getByRole("navigation", { name: "breadcrumb" });
  expect(
    [...crumbs.querySelectorAll("button")].at(-1)?.textContent,
  ).toBe(folder);
  expect(screen.queryByText("no directory")).toBeNull();
});
