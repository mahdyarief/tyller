import { App } from "@/app/App";
import { useTopic } from "@/core/state";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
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
vi.mock("@/features/settings/appearance/themeEditBridge", () => ({
  installThemeEditing: vi.fn(),
}));
vi.mock("@/app/repositoryViews", async (original) => {
  const actual = await original<typeof import("@/app/repositoryViews")>();
  return {
    ...actual,
    FileExplorer: (p: any) => (
      <button
        type="button"
        data-testid="mock-open-to-side"
        data-root={p.rootPath}
        onClick={() => p.onOpenFileToSide?.("/work/file.txt")}
      >
        Open to the Side
      </button>
    ),
  };
});
vi.mock("@/app/windowLifecycle", () => ({
  createWindowLifecycle: () => ({
    close: { pending: () => null, request: vi.fn(), cancel: vi.fn() },
  }),
}));

const ipc = vi.hoisted(() => ({
  openSettingsWindow: vi.fn(async () => null),
  controlFrontendReady: vi.fn(async () => {}),
  workspaceCommand: vi.fn(async () => null),
  workspacePane: vi.fn(async () => null),
  scmGetTarget: vi.fn(async () => null),
  scmPlanContext: vi.fn(async () => ({ live: true, summaryPath: "/work", graphPath: "/work" })),
  fsWarmIndex: vi.fn(async () => null),
  paletteQuery: vi.fn(),
  paletteRecordUse: vi.fn(async () => null),
  scmOpen: vi.fn(async () => ({ summaryTopic: "git:1", repoRoot: "/work" })),
  ptyShellName: vi.fn(async () => "sh"),
  wslHome: vi.fn(),
  ptyListShells: vi.fn(async () => []),
  explorerOpen: vi.fn(async () => "root-id"),
  explorerSetExpanded: vi.fn(async () => null),
  explorerSetPreferences: vi.fn(async () => null),
}));

vi.mock("@/core/commands", () => ({
  commands: ipc,
  setRenderedWorkspaceStamp: vi.fn(),
  renderedWorkspaceStamp: vi.fn(() => null),
  useWorkspaceStamp: vi.fn(() => () => null),
}));

vi.mock("@/core/state", () => {
  // placeholder, replaced in beforeEach via vi.mocked? We'll define factory reading globals.
  return {
    useTopic: vi.fn(),
    useStateStreamToken: () => () => "session",
  };
});

// Signals shared with tests.
let workspaceSignal: ReturnType<typeof createSignal<any>>;
let tabsSignal: ReturnType<typeof createSignal<any[]>>;
let activeSignal: ReturnType<typeof createSignal<number>>;
let spaceIdSignal: ReturnType<typeof createSignal<string>>;
let nodesSignal: ReturnType<typeof createSignal<Record<string, any>>>;
let groupsSignal: ReturnType<typeof createSignal<any>>;
let metaSignal: ReturnType<typeof createSignal<any>>;

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
      unobserve() {}
    },
  );
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }));
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(72);
  localStorage.clear();
  workspaceSignal = createSignal({ activeId: "a", spaces: [{ id: "a", name: "Project", root: "/work", env: { kind: "local" } }] });
  tabsSignal = createSignal([
    { id: 1, kind: "editor", title: "File 1", path: "/work/1.txt", preview: false, cold: false, dirty: false, overrideLanguage: null },
  ]);
  activeSignal = createSignal(1);
  spaceIdSignal = createSignal("a");
  groupsSignal = createSignal<any>(undefined);
  nodesSignal = createSignal<Record<string, any>>({});
  metaSignal = createSignal<any>({ root: "/work", expanded: [], preferences: { showHidden: false, gitDecorations: true } });

  // reset nodes
  const root = "/work";
  const file = "/work/file.txt";
  nodesSignal[1]({
    [root]: { entry: { name: "work", kind: "dir", gitignored: false, size: 0, mtime: 0 }, children: [file], error: null, gitStatus: null },
    [file]: { entry: { name: "file.txt", kind: "file", gitignored: false, size: 0, mtime: 0 }, children: null, error: null, gitStatus: null },
  });
  metaSignal[1]({ root, expanded: [], preferences: { showHidden: false, gitDecorations: true } });

  workspaceSignal[1]({ activeId: spaceIdSignal[0](), spaces: [{ id: spaceIdSignal[0](), name: "Project", root: "/work", env: { kind: "local" } }] });

  vi.mocked(useTopic as any).mockImplementation((name: string) => {
    if (name === "workspace")
      return {
        get value() {
          const sid = spaceIdSignal[0]();
          return { activeId: sid, spaces: [{ id: sid, name: "Project", root: "/work", env: { kind: "local" } }] };
        },
      };
    if (name.startsWith("space:"))
      return {
        get value() {
          return {
            tabs: tabsSignal[0](),
            tabMru: tabsSignal[0]().map((t: any) => t.id),
            activeTabId: activeSignal[0](),
            tabGroups: name === "space:a" ? groupsSignal[0]() : undefined,
          };
        },
      };
    if (name === "explorer:root-id" || name.startsWith("explorer:root-id"))
      return {
        get value() {
          return name.endsWith(":meta") ? metaSignal[0]() : nodesSignal[0]();
        },
      };
    return {} as any;
  });

  (ipc.workspaceCommand as any).mockImplementation(async (arg?: any) => {
    if (arg?.kind === "openTab") return 2;
    if (arg?.kind === "focusTab") {
      activeSignal[1](arg.tabId);
      return null;
    }
    if (arg?.kind === "splitCard") {
      const rest = tabsSignal[0]().map((t: any) => t.id).filter((id: number) => id !== arg.tabId);
      groupsSignal[1]([{ tabs: [...rest, arg.tabId], activeTabId: rest[0], layout: { kind: "split", id: 1, dir: "row", ratios: [0.5, 0.5], children: [
        { kind: "card", tabs: rest, activeTabId: rest[0] },
        { kind: "card", tabs: [arg.tabId], activeTabId: arg.tabId },
      ] } }]);
      return null;
    }
    if (arg?.kind === "joinCard") {
      groupsSignal[1]([{ tabs: tabsSignal[0]().map((t: any) => t.id), activeTabId: arg.tabId }]);
      activeSignal[1](arg.tabId);
      return null;
    }
    return null;
  });
  ipc.explorerOpen.mockResolvedValue("root-id");
  ipc.explorerSetExpanded.mockResolvedValue(null);
  ipc.explorerSetPreferences.mockResolvedValue(null);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

function divider() {
  return screen.queryByRole("separator", { name: "Resize columns" });
}

const file = (id: number) => ({ id, kind: "editor", title: `File ${id}`, path: `/work/${id}.txt`, preview: false, cold: false, dirty: false, overrideLanguage: null });
/** Files 1 and 2 as sub tabs of one main tab. */
const twoSubTabs = () => {
  tabsSignal[1]([file(1), file(2)]);
  groupsSignal[1]([{ tabs: [1, 2], activeTabId: 1 }]);
};
/** The tabs with this name in the rows of the cards, not in the strip above. */
const subTab = (name: string) =>
  waitFor(() => {
    const rows = [...document.querySelectorAll<HTMLElement>("[data-card]:not([hidden])")];
    const [tab] = rows.flatMap((row) => within(row).queryAllByRole("tab", { name }));
    if (!tab) throw new Error(`no sub tab ${name}`);
    return tab;
  });
const sent = () => (ipc.workspaceCommand as any).mock.calls.map((c: any[]) => c[0]);

it("opens a file to the side in a card of its own", async () => {
  render(() => <App registry={{ editor: () => null }} />);
  fireEvent.click(await screen.findByTestId("mock-open-to-side"));
  await waitFor(() =>
    expect(sent()).toContainEqual({ kind: "splitCard", tabId: 2, targetTabId: 1, edge: "right" }),
  );
  expect(sent().find((c: any) => c.kind === "openTab")).toMatchObject({ activate: false, tab: { kind: "editor", path: "/work/file.txt" } });
  await waitFor(() => expect(divider()).not.toBeNull());
});

it("splits a tab off with its own strip, per Space", async () => {
  twoSubTabs();
  const view = render(() => <App registry={{ editor: () => null }} />);
  fireEvent.contextMenu(await subTab("File 2"));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Split right" }));
  await waitFor(() => expect(divider()).not.toBeNull());
  const strips = [...view.container.querySelectorAll("[data-card] [role=tablist]")];
  expect(strips.map((s) => s.textContent)).toEqual(["File 1", "File 2"]);
  expect(view.container.querySelectorAll(".card-content:not([hidden])")).toHaveLength(2);
  await waitFor(() => expect(sent()).toContainEqual({ kind: "focusTab", tabId: 2 }));
  spaceIdSignal[1]("b");
  flush();
  await waitFor(() => expect(divider()).toBeNull());
  spaceIdSignal[1]("a");
  flush();
  await waitFor(() => expect(divider()).not.toBeNull());
});

it("opens a terminal beside a tab that is alone in its card", async () => {
  render(() => <App registry={{ editor: () => null }} />);
  fireEvent.contextMenu(await subTab("File 1"));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Split down" }));
  await waitFor(() =>
    expect(sent()).toContainEqual({ kind: "splitCard", tabId: 2, targetTabId: 1, edge: "down" }),
  );
  expect(sent().find((c: any) => c.kind === "openTab")).toMatchObject({ activate: false, tab: { kind: "terminal" } });
});

it("keeps the content of a tab mounted while the cards change", async () => {
  tabsSignal[1]([file(1), file(2)]);
  const view = render(() => <App registry={{ editor: () => <i data-testid="body" /> }} />);
  await screen.findAllByTestId("body");
  const before = view.getAllByTestId("body");
  await (ipc.workspaceCommand as any)({ kind: "splitCard", tabId: 2 });
  flush();
  await waitFor(() => expect(divider()).not.toBeNull());
  expect(view.getAllByTestId("body")).toEqual(before);
});

it("joins a card with its neighbour in one command, also when maximized", async () => {
  tabsSignal[1]([file(1), file(2)]);
  const view = render(() => <App registry={{ editor: () => <i data-testid="body" /> }} />);
  await screen.findAllByTestId("body");
  const before = view.getAllByTestId("body");
  expect(screen.queryByRole("button", { name: "Join with neighbouring card" })).toBeNull();
  for (const maximized of [false, true]) {
    await (ipc.workspaceCommand as any)({ kind: "splitCard", tabId: 2 });
    flush();
    await waitFor(() => expect(divider()).not.toBeNull());
    if (maximized) {
      fireEvent.click(screen.getAllByRole("button", { name: "Maximize pane" })[1]);
      await waitFor(() => expect(divider()).toBeNull());
    }
    (ipc.workspaceCommand as any).mockClear();
    const buttons = [...view.container.querySelectorAll<HTMLElement>("[data-card]:not([hidden])")]
      .map((row) => within(row).getByRole("button", { name: "Join with neighbouring card" }));
    fireEvent.click(buttons.at(-1)!);
    await waitFor(() => expect(rowTabs()).toEqual(["File 1", "File 2"]));
    expect(sent()).toEqual([{ kind: "joinCard", tabId: 2, activate: true }]);
    expect(divider()).toBeNull();
    expect(screen.queryByRole("button", { name: "Restore panes" })).toBeNull();
    expect(view.getAllByTestId("body")).toEqual(before);
  }
});

it("opens a terminal beside a card in the home of its own environment only", async () => {
  let arrive!: (path: string) => void;
  ipc.wslHome.mockReturnValue(new Promise((resolve) => { arrive = resolve; }));
  const [env, setEnv] = createSignal<any>({ kind: "local" });
  const topics = vi.mocked(useTopic as any).getMockImplementation() as any;
  vi.mocked(useTopic as any).mockImplementation((name: string) =>
    name === "workspace"
      ? { get value() { return { activeId: "a", spaces: [{ id: "a", name: "Project", root: null, env: env() }] }; } }
      : topics(name),
  );
  render(() => <App registry={{ editor: () => null }} />);
  const opened = async (count: number) => {
    fireEvent.contextMenu(await subTab("File 1"));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Split down" }));
    const opens = () => sent().filter((c: any) => c.kind === "openTab");
    await waitFor(() => expect(opens()).toHaveLength(count));
    groupsSignal[1](undefined);
    flush();
    return opens().at(-1).tab.cwd;
  };
  await waitFor(() => expect(screen.getByTestId("mock-open-to-side").dataset.root).toBe("/home"));
  expect(await opened(1)).toBe("/home");
  setEnv({ kind: "wsl", distro: "Debian" });
  flush();
  expect(await opened(2)).toBeNull();
  arrive("/home/debian");
  await waitFor(() => expect(screen.getByTestId("mock-open-to-side").dataset.root).toBe("/home/debian"));
  expect(await opened(3)).toBe("/home/debian");
});

const terminal = (id: number, cwd: string, more = {}) => ({
  id, kind: "terminal", title: `shell ${id}`, cwd, blocks: false, private: false,
  tree: { kind: "leaf", id, cwd }, activeLeafId: id, ...more,
});
const rowTabs = () =>
  [...document.querySelectorAll("[data-card]:not([hidden]) [role=tab]")].map((e) => e.textContent);

it("draws the row of the main tab in front, also for one tab", async () => {
  tabsSignal[1]([file(1), file(2), file(3)]);
  groupsSignal[1]([{ tabs: [1, 2], activeTabId: 1 }]);
  render(() => <App registry={{ editor: () => <i data-testid="body" /> }} />);
  await screen.findAllByTestId("body");
  const before = screen.getAllByTestId("body");
  expect(rowTabs()).toEqual(["File 1", "File 2"]);
  activeSignal[1](3);
  flush();
  await waitFor(() => expect(rowTabs()).toEqual(["File 3"]));
  activeSignal[1](1);
  flush();
  await waitFor(() => expect(rowTabs()).toEqual(["File 1", "File 2"]));
  expect(screen.getAllByTestId("body")).toEqual(before);
});

it("shows one entry per main tab above, brings up its tab in front, and + makes a new one", async () => {
  tabsSignal[1]([terminal(1, "/work"), terminal(2, "/work"), terminal(3, "/work/src")]);
  groupsSignal[1]([{ tabs: [1, 2], activeTabId: 2 }]);
  activeSignal[1](3);
  render(() => <App />);
  const strip = await screen.findByRole("tablist", { name: "Main tabs" });
  const entries = within(strip).getAllByRole("tab");
  expect(entries).toHaveLength(2);
  expect(entries.map((e) => e.getAttribute("aria-selected"))).toEqual(["false", "true"]);
  // A press without a pointer, as from the keyboard.
  fireEvent.click(entries[0], { detail: 0 });
  await waitFor(() => expect(sent()).toContainEqual({ kind: "focusTab", tabId: 2 }));
  fireEvent.click(screen.getByRole("button", { name: "New main tab" }));
  await waitFor(() => expect(sent()).toContainEqual({ kind: "openWorkspace", spaceId: "a", cwd: "/work" }));
});

it("opens a terminal in the folder of the card whose split button is pressed", async () => {
  tabsSignal[1]([terminal(1, "/work"), terminal(3, "/work/src")]);
  await (ipc.workspaceCommand as any)({ kind: "splitCard", tabId: 3 });
  render(() => <App />);
  await waitFor(() => expect(screen.getAllByRole("button", { name: "Split down" })).toHaveLength(2));
  fireEvent.click(screen.getAllByRole("button", { name: "Split down" })[1]);
  await waitFor(() =>
    expect(sent()).toContainEqual({ kind: "splitCard", tabId: 2, targetTabId: 3, edge: "down" }),
  );
  expect(sent().find((c: any) => c.kind === "openTab")).toMatchObject({ activate: false, tab: { kind: "terminal", cwd: "/work/src" } });
  await waitFor(() => expect(sent()).toContainEqual({ kind: "focusTab", tabId: 2 }));
});

const splitKey = () =>
  fireEvent.keyDown(window, { key: "D", code: "KeyD", ctrlKey: true, shiftKey: true });

it("splits the card with the key", async () => {
  tabsSignal[1]([terminal(1, "/work/src")]);
  render(() => <App />);
  await waitFor(() => expect(rowTabs()).toHaveLength(1));
  await vi.dynamicImportSettled();
  splitKey();
  await waitFor(() =>
    expect(sent()).toContainEqual({ kind: "splitCard", tabId: 2, targetTabId: 1, edge: "right" }),
  );
  expect(ipc.workspacePane).not.toHaveBeenCalled();
});

it("keeps splitting inside a tab that has splits, and inside a private terminal", async () => {
  const leaf = (id: number) => ({ kind: "leaf", id, cwd: "/work" });
  tabsSignal[1]([
    terminal(1, "/work", { tree: { kind: "split", id: 9, dir: "row", ratios: [0.5, 0.5], children: [leaf(1), leaf(5)] } }),
    terminal(3, "/work", { private: true }),
  ]);
  render(() => <App />);
  await waitFor(() => expect(rowTabs()).toHaveLength(1));
  await vi.dynamicImportSettled();
  splitKey();
  await waitFor(() => expect(ipc.workspacePane).toHaveBeenCalledWith(1, { kind: "split", direction: "row" }));
  activeSignal[1](3);
  flush();
  splitKey();
  await waitFor(() => expect(ipc.workspacePane).toHaveBeenCalledWith(3, { kind: "split", direction: "row" }));
  expect(sent().some((c: any) => c.kind === "openTab")).toBe(false);
});

it("uses the card a person presses", async () => {
  tabsSignal[1]([file(1), file(2)]);
  await (ipc.workspaceCommand as any)({ kind: "splitCard", tabId: 2 });
  const view = render(() => <App registry={{ editor: () => null }} />);
  await waitFor(() => expect(divider()).not.toBeNull());
  fireEvent.pointerDown(view.container.querySelectorAll(".card-content")[1]);
  await waitFor(() => expect(sent()).toContainEqual({ kind: "focusTab", tabId: 2 }));
  flush();
  expect(view.container.querySelector("[data-current]")?.getAttribute("data-card")).toBe("2");
});

it("moves the explorer with the terminal while git and authorization keep the Space folder", async () => {
  tabsSignal[1]([terminal(1, "/work/src"), terminal(2, "/etc")]);
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  const shown = async () => (await view.findByTestId("mock-open-to-side")).dataset.root;
  const gitRoots = () =>
    (ipc.scmPlanContext.mock.calls as unknown as [string, string, { explorerRoot: string }][])
      .map(([, , input]) => input.explorerRoot);
  expect(await shown()).toBe("/work/src");
  const mounted = view.getByTestId("mock-open-to-side");
  activeSignal[1](2);
  flush();
  expect(await shown()).toBe("/work");
  // The same explorer moved; it was not built again.
  expect(view.getByTestId("mock-open-to-side")).toBe(mounted);
  expect(gitRoots().length).toBeGreaterThan(0);
  expect(new Set(gitRoots())).toEqual(new Set(["/work"]));
});
