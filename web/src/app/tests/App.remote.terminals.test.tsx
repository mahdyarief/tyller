// @vitest-environment jsdom
import { App } from "@/app/App";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { places } from "@/features/explorer/lib/places";
import { useTopic } from "@/core/state";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createEffect, createSignal, flush, onCleanup, untrack } from "solid-js";
import { showPane } from "@/web/terminal/hiddenPanes";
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
vi.mock("@/core/commands", () => ({
  commands: {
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
    explorerOpen: vi.fn(async () => "root-id"),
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

type Pane = {
  tabId: number;
  visible: boolean;
  spaceId: () => string | null;
  warmRank?: number;
  warmLimit?: number;
  warmNow?: boolean;
};
const mounted = new Map<number, Pane>();
let mounts: number[] = [];
vi.mock("@/web/terminal/RemoteTerminal", () => ({
  RemoteTerminalView: (props: Pane) => {
    const id = untrack(() => props.tabId);
    mounted.set(id, props);
    mounts.push(id);
    onCleanup(() => mounted.delete(id));
    createEffect(() => props.visible, () => {});
    return <i data-testid={`terminal-${id}`} />;
  },
}));

const terminal = (id: number, cold = true) => ({
  id,
  kind: "terminal",
  title: "shell",
  cwd: "/work",
  cold,
  blocks: false,
  tree: { kind: "leaf", id: id * 10, cwd: "/work" },
  activeLeafId: id * 10,
});
type View = { activeTabId: number; tabMru: number[]; tabs: unknown[] };
const view = (active: number, ids: number[]): View => ({
  activeTabId: active,
  tabMru: [active],
  tabs: ids.map((id) => terminal(id)),
});

beforeEach(() => {
  mounted.clear();
  mounts = [];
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
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

/** A host with the Spaces "a" and "b", whose topics the test sets. */
async function open() {
  const [active, setActive] = createSignal("a");
  const [ids, setIds] = createSignal(["a", "b"]);
  const [a, setA] = createSignal<View | undefined>(view(1, [1, 2]));
  const [b, setB] = createSignal<View | undefined>(view(3, [3]));
  vi.mocked(useTopic).mockImplementation(((name: string) => ({
    get value() {
      if (name === "workspace")
        return {
          activeId: active(),
          spaces: ids().map((id) => ({
            id, name: id, root: "/work", env: { kind: "local" },
          })),
        };
      if (name === "space:a") return a();
      if (name === "space:b") return b();
      return undefined;
    },
  })) as never);
  const page = render(() => <App />);
  await vi.dynamicImportSettled();
  await vi.waitFor(() => expect(mounted.get(1)?.visible).toBe(true));
  return { page, setActive, setIds, setA, setB };
}
const visible = () => [...mounted.values()].filter((p) => p.visible).map((p) => p.tabId);

it("a tab switch keeps terminals the host's own window never opened", async () => {
  const { setA } = await open();
  setA(view(2, [1, 2]));
  flush();
  setA(view(1, [1, 2]));
  flush();
  expect(visible()).toEqual([1]);
  expect(mounts.filter((id) => id === 1 || id === 2).sort()).toEqual([1, 2]);
});

it("a Space switch keeps the terminals left and shows them before the Space answers", async () => {
  const { page, setActive, setA } = await open();
  const first = page.getByTestId("terminal-1");
  setActive("b");
  flush();
  await vi.waitFor(() => expect(visible()).toEqual([3]));
  expect(page.getByTestId("terminal-1")).toBe(first);
  // Each pane still belongs to its own Space.
  expect([mounted.get(1)!.spaceId(), mounted.get(3)!.spaceId()]).toEqual(["a", "b"]);

  // Back: the host has not sent the tabs of "a" yet.
  setA(undefined);
  setActive("a");
  await vi.waitFor(() => expect(visible()).toEqual([1]));
  setA(view(1, [1, 2]));
  flush();
  expect(visible()).toEqual([1]);
  expect(page.getByTestId("terminal-1")).toBe(first);
  expect(mounts.filter((id) => id === 1)).toEqual([1]);
});

it("a closed tab and a lost Space end their kept terminals", async () => {
  const { setActive, setIds, setA } = await open();
  setA(view(1, [1]));
  flush();
  expect(mounted.has(2)).toBe(false);
  setActive("b");
  flush();
  expect(mounted.has(1)).toBe(true);
  setIds(["b"]);
  flush();
  expect(mounted.has(1)).toBe(false);
  expect(visible()).toEqual([3]);
});

it("a terminal moved to another Space belongs to that one only", async () => {
  const { setActive, setB } = await open();
  setActive("b");
  await vi.waitFor(() => expect(visible()).toEqual([3]));
  setB(view(1, [3, 1]));
  await vi.waitFor(() => expect(visible()).toEqual([1]));
  expect(mounted.get(1)!.spaceId()).toBe("b");
  setActive("a");
  await vi.waitFor(() => expect(visible()).not.toContain(3));
});

it("ranks the shown Space's terminals by last use, and those of no other Space", async () => {
  const { setActive, setA } = await open();
  setA({ ...view(1, [1, 2, 4, 5]), tabMru: [1, 5, 2] });
  flush();
  await vi.waitFor(() => expect(mounted.has(5)).toBe(true));
  const order = () =>
    [...mounted.values()]
      .filter((p) => p.warmRank !== undefined)
      .sort((x, y) => x.warmRank! - y.warmRank!)
      .map((p) => p.tabId);
  expect(order()).toEqual([1, 5, 2, 4]);
  expect(mounted.get(5)!.warmLimit).toBeUndefined();
  setActive("b");
  await vi.waitFor(() => expect(visible()).toEqual([3]));
  expect(order()).toEqual([3]);
});

it("draws at most two terminals ahead on a narrow screen", async () => {
  vi.stubGlobal("matchMedia", () => ({
    matches: true, addEventListener() {}, removeEventListener() {},
  }));
  await open();
  expect(mounted.get(2)!.warmLimit).toBe(2);
});

/** The page with its real `tabs` module: Space "a" is shown, `others` are not. */
async function openHeld(others: Record<string, View>, window = "remote-1") {
  const [active, setActive] = createSignal("a");
  const [ids, setIds] = createSignal(["a", ...Object.keys(others)]);
  const subscribed: string[] = [];
  const views: Record<string, View> = { a: view(1, [1, 2, 4, 5]), ...others };
  vi.mocked(useTopic).mockImplementation(((name: string) => {
    if (name.startsWith("space:")) {
      subscribed.push(name.slice(6));
      onCleanup(() => subscribed.splice(subscribed.indexOf(name.slice(6)), 1));
    }
    return {
      get value() {
        if (name === "workspace")
          return {
            activeId: active(),
            spaces: ids().map((id) => ({
              id, name: id, root: "/work", env: { kind: "local" },
              view: id === "a" ? "remote-1" : window,
            })),
          };
        return views[name.slice(6)];
      },
    };
  }) as never);
  vi.stubGlobal("EventSource", class { addEventListener() {} close() {} });
  const tabs = await import("@/web/tabs");
  render(() => <App tabs={tabs} />);
  await vi.dynamicImportSettled();
  await vi.waitFor(() => expect(mounted.get(1)?.visible).toBe(true));
  // The mocked terminal does not report itself: a drawn one is on screen.
  const pane = showPane();
  onTestFinished(() => pane.gone());
  return { setActive, setIds, subscribed, pane };
}
const ranked = () =>
  [...mounted.values()]
    .filter((p) => p.warmRank !== undefined)
    .sort((x, y) => x.warmRank! - y.warmRank!)
    .map((p) => p.tabId);

it("asks for the other Spaces only when the shown terminal is drawn, then ranks their first terminals before a fourth tab", async () => {
  const { subscribed, pane } = await openHeld({ b: view(12, [11, 12]), c: view(13, [13]) });
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(subscribed).toEqual(["a"]);
  pane.drawn(true);
  await vi.waitFor(() => expect(mounted.has(13)).toBe(true), 3000);
  expect(ranked()).toEqual([1, 2, 4, 12, 13, 5]);
  expect(mounted.has(11)).toBe(false);
  expect(visible()).toEqual([1]);
  expect(mounted.get(12)!.spaceId()).toBe("b");
});

it("opens a held Space with the terminal drawn ahead, and drops a revoked one", async () => {
  const { setActive, setIds, subscribed, pane } = await openHeld({ b: view(12, [11, 12]), c: view(13, [13]) });
  pane.drawn(true);
  await vi.waitFor(() => expect(mounted.has(13)).toBe(true), 3000);
  setIds(["a", "b"]);
  await vi.waitFor(() => expect(mounted.has(13)).toBe(false));
  expect(subscribed).not.toContain("c");
  setActive("b");
  await vi.waitFor(() => expect(visible()).toEqual([12]));
  expect(mounts.filter((id) => id === 12)).toEqual([12]);
});

it("does not hold a Space that another page shows", async () => {
  const { subscribed, pane } = await openHeld({ b: view(12, [12]) }, "remote-2");
  pane.drawn(true);
  await new Promise((resolve) => setTimeout(resolve, 700));
  expect(subscribed).toEqual(["a"]);
  expect(mounted.has(12)).toBe(false);
});

it("draws the terminal of a Space at once when its row is pressed", async () => {
  await openHeld({ b: view(12, [11, 12]), c: view(13, [13]) });
  // Before the shown terminal is drawn: the menu alone asks for the Spaces.
  fireEvent.click(document.querySelector('button[title^="Spaces"]')!);
  const row = await vi.waitFor(() => {
    const found = document.querySelector('[data-space-id="b"]');
    expect(found).not.toBeNull();
    expect(mounted.has(12)).toBe(true);
    return found!;
  }, 3000);
  expect(mounted.get(12)!.warmNow).toBe(false);
  fireEvent.pointerDown(row);
  flush();
  expect([...mounted.values()].filter((p) => p.warmNow).map((p) => p.tabId)).toEqual([12]);
  expect(visible()).toEqual([1]);
});

it("a Space that leaves the list takes its held explorer folders with it", async () => {
  const { setIds } = await open();
  const place = { row: 0, active: null, selected: new Set<string>(), anchor: null };
  places.clear();
  places.set("a|local|/work", place);
  places.set("b|local|/work", place);
  setIds(["a"]);
  flush();
  expect([...places.keys()]).toEqual(["a|local|/work"]);
});
