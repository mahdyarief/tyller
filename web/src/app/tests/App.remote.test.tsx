// @vitest-environment jsdom
import { App } from "@/app/App";
import { commands } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";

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
    close: {
      pending: () => null,
      request: vi.fn(),
      cancel: vi.fn(),
    },
  }),
}));
const openExplorer = vi.hoisted(() => ({ calls: [] as unknown[][] }));
vi.mock("@/core/commands", () => ({
  commands: {
    agentFocus: vi.fn(async () => null),
    hostSetEnabled: vi.fn(async () => null),
    settingsUpdate: vi.fn(async () => 1),
    openSettingsWindow: vi.fn(async () => null),
    controlFrontendReady: vi.fn(async () => {}),
    workspaceCommand: vi.fn(async () => null),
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
    // A terminal cwd outside the space root must not leak into the remote explorer.
    explorerOpen: vi.fn(async (...args: unknown[]) => {
      openExplorer.calls.push(args);
      return "root-id";
    }),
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
}));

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
  vi.mocked(useTopic).mockImplementation(((name: string) => {
    if (name === "workspace") {
      return {
        value: {
          activeId: "a",
          spaces: [
            { id: "a", name: "Project", root: "/work", env: { kind: "local" } },
          ],
        },
      };
    }
    if (name === "space:a") {
      return { value: { activeTabId: 1, tabMru: [1], tabs: [] } };
    }
    return {};
  }) as never);
});

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

it.each([
  ["/app/", 1.25, 1.35],
  ["/app/", 1.3, 1.4],
  ["desktop", 1.3, 1.4],
] as const)(
  "%s applies UI zoom %s from settings on change and remount",
  async (page, zoomLevel, next) => {
    if (page === "desktop") setRemoteContext(null);
    vi.stubGlobal("__TYLLER_REMOTE__", page === "/app/");
    const [level, publish] = createSignal<{ zoomLevel: number }>();
    const settings = {
      get value() {
        return { lspActivation: {}, ...level() };
      },
    };
    vi.mocked(useTopic).mockImplementation((name) =>
      name === "settings" ? settings : {},
    );
    const zoom = () =>
      document.documentElement.style.getPropertyValue("--app-zoom");
    const view = render(() => <App />);
    await vi.dynamicImportSettled();
    expect(zoom()).toBe("1");
    expect(view.container.querySelectorAll(".zoom-content")).toHaveLength(1);
    publish({ zoomLevel });
    flush();
    expect.soft(zoom()).toBe(String(zoomLevel));
    view.unmount();
    expect(zoom()).toBe("");

    render(() => <App />);
    await vi.dynamicImportSettled();
    expect.soft(zoom()).toBe(String(zoomLevel));
    expect(commands.settingsUpdate).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: "=", ctrlKey: true });
    expect
      .soft(commands.settingsUpdate)
      .toHaveBeenCalledExactlyOnceWith({ zoomLevel: next }, null);
    expect.soft(zoom()).toBe(String(zoomLevel));
    fireEvent.keyDown(window, { key: "0", ctrlKey: true });
    expect(commands.settingsUpdate).toHaveBeenLastCalledWith(
      { zoomLevel: 1 },
      null,
    );
    publish({ zoomLevel: 1 });
    flush();
    expect(zoom()).toBe("1");
  },
);

it("remote /app/ opens palette and settings and shows the default sidebar views", async () => {
  const view = render(() => <App />);
  await vi.dynamicImportSettled();

  // As in the React app: the palette opens, Settings opens as #settings.
  const palette = view.getByRole("button", { name: "Command palette" });
  const settings = view.getByRole("button", { name: "Settings" });
  expect((palette as HTMLButtonElement).disabled).toBe(false);
  expect((settings as HTMLButtonElement).disabled).toBe(false);
  settings.click();
  expect(location.hash).toBe("#settings");
  location.hash = "";

  const files = view.getByRole("button", { name: "Files" });
  const git = view.getByRole("button", { name: "Git" });
  const labels = [
    ...view.container.querySelectorAll("button[aria-pressed]"),
  ].map((button) => button.getAttribute("aria-label"));
  expect(labels).toEqual([
    "Files",
    "Git",
    "Problems",
    "Diagrams",
    "Mind maps",
    "Desktop",
  ]);
  expect(files.getAttribute("aria-pressed")).toBe("true");
  expect(git.getAttribute("aria-pressed")).toBe("false");
  expect(view.queryByRole("button", { name: "Panels" })).toBeNull();
});

it("remote /app/ opens the explorer at the space root, not the terminal cwd", async () => {
  vi.mocked(useTopic).mockImplementation(((name: string) => {
    if (name === "workspace") {
      return {
        value: {
          activeId: "a",
          spaces: [
            { id: "a", name: "Project", root: "/work", env: { kind: "local" } },
          ],
        },
      };
    }
    if (name === "space:a") {
      return {
        value: {
          activeTabId: 1,
          tabMru: [1],
          tabs: [
            {
              id: 1,
              kind: "terminal",
              title: "shell",
              tree: { kind: "leaf", id: 1, cwd: "/home" },
              activeLeafId: 1,
            },
          ],
        },
      };
    }
    return {};
  }) as never);
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  await vi.waitFor(() => expect(openExplorer.calls.length).toBeGreaterThan(0));
  for (const call of openExplorer.calls) expect(call[1]).toBe("/work");
  view.unmount();
});

// [case, tabs' folders, active tab, MRU, Space root, explorer folder]
it.each([
  ["a folder below the root", { 1: "/work/src" }, 1, [1], "/work", "/work/src"],
  ["the active one of two tabs", { 1: "/work/a", 2: "/work/b" }, 2, [2, 1], "/work", "/work/b"],
  ["the last terminal under an editor", { 1: "/work/a", 2: "/work/b" }, 9, [9, 1, 2], "/work", "/work/a"],
  ["nothing without a Space root", { 1: "/home" }, 1, [1], null, null],
] as const)("remote /app/ explorer follows %s", async (_name, cwds, active, mru, root, shown) => {
  openExplorer.calls.length = 0;
  vi.mocked(useTopic).mockImplementation(((name: string) => {
    if (name === "workspace")
      return {
        value: {
          activeId: "a",
          spaces: [{ id: "a", name: "Project", root, env: { kind: "local" } }],
        },
      };
    if (name === "space:a")
      return {
        value: {
          activeTabId: active,
          tabMru: mru,
          tabs: [
            ...Object.entries(cwds).map(([id, cwd]) => ({
              id: Number(id),
              kind: "terminal",
              title: "shell",
              // A split: only the focused pane counts.
              tree: {
                kind: "split",
                id: Number(id) * 10,
                dir: "row",
                ratios: [0.5, 0.5],
                children: [
                  { kind: "leaf", id: Number(id), cwd },
                  { kind: "leaf", id: Number(id) + 100, cwd: "/work/other" },
                ],
              },
              activeLeafId: Number(id),
            })),
            { id: 9, kind: "editor", title: "x.ts", path: "/work/x.ts" },
          ],
        },
      };
    return {};
  }) as never);
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  if (shown) {
    await vi.waitFor(() => expect(openExplorer.calls.length).toBeGreaterThan(0));
    for (const call of openExplorer.calls) expect(call[1]).toBe(shown);
  } else {
    expect(await view.findByText("No folder for this space")).toBeTruthy();
    expect(openExplorer.calls).toEqual([]);
  }
  view.unmount();
});

it("remote /app/ shows the App/Monitor switch", async () => {
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  const group = await view.findByRole("radiogroup", { name: "Remote view" });
  expect(group).toBeTruthy();
  expect(
    view.getByRole("radio", { name: "App" }).getAttribute("aria-checked"),
  ).toBe("true");
  expect(view.getByRole("radio", { name: "Monitor" })).toBeTruthy();
});

it("remote /app/ Git view renders the read-only notice instead of an empty panel", async () => {
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  fireEvent.click(view.getByRole("button", { name: "Git" }));
  flushSidebar(view);
  expect(await view.findByText("Source Control")).toBeTruthy();
  expect(
    await view.findByText("The active workspace is not inside a Git repository."),
  ).toBeTruthy();
});

function flushSidebar(view: ReturnType<typeof render>) {
  // Sidebar view changes render on the next microtask.
  const panel = view.container.querySelector(".tyller-panel-in");
  expect(panel).toBeTruthy();
}

it.each([
  ["phone", true],
  ["desktop", false],
])("toggles the sidebar with the same header button on a %s", async (_, phone) => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: phone && query.includes("max-width"),
    media: query,
    addEventListener() {},
    removeEventListener() {},
  }));
  // The desktop sidebar collapses by its measured size.
  const width = vi.spyOn(HTMLElement.prototype, "clientWidth", "get");
  width.mockReturnValue(1000);
  onTestFinished(() => width.mockRestore());
  localStorage.clear();
  const view = render(() => <App />);
  const button = await view.findByRole("button", { name: "Toggle sidebar" });
  const shown = () =>
    phone
      ? view.queryByRole("dialog", { name: "Sidebar" }) !== null
      : view.container.querySelector("[inert]") === null;
  await Promise.resolve();
  const first = shown();
  expect(first).toBe(!phone);
  for (const open of [!first, first, !first]) {
    fireEvent.click(button);
    await vi.waitFor(() => expect(shown()).toBe(open));
    await vi.waitFor(() =>
      expect(button.getAttribute("aria-expanded")).toBe(String(open)),
    );
  }
});
