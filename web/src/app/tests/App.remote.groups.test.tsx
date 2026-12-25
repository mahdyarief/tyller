import { App } from "@/app/App";
import { useTopic } from "@/core/state";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const page = vi.hoisted(() => ({ focusTab: vi.fn(), closeTab: vi.fn(), run: vi.fn(async () => true) }));
vi.mock("@/core/commands", () => ({
  commands: new Proxy({}, { get: (all: any, name: string) => (all[name] ??= vi.fn(async () => null)) }),
  setRenderedWorkspaceStamp: vi.fn(),
  renderedWorkspaceStamp: vi.fn(() => null),
  useWorkspaceStamp: vi.fn(() => () => null),
}));
vi.mock("@/core/state", () => ({
  useTopic: vi.fn(),
  useStateStreamToken: () => () => "session",
}));

const tab = (id: number, more = {}) => ({
  id, kind: "terminal", title: `Tab ${id}`, customTitle: `Tab ${id}`, cwd: "/work", blocks: false, private: false,
  cold: false, tree: { kind: "leaf", id: id * 10, cwd: "/work" }, activeLeafId: id * 10, ...more,
});
const tabs = [tab(1), tab(2), tab(3), tab(4)];
const groups = [{ tabs: [1, 2, 3], activeTabId: 3 }];
let show: (id: number) => void;
let settings: Record<string, unknown>;

beforeEach(() => {
  settings = {};
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });
  const [active, setActive] = createSignal(2);
  show = (id) => { setActive(id); flush(); };
  vi.mocked(useTopic).mockImplementation(((name: string) => {
    if (name === "workspace")
      return { value: { activeId: "a", spaces: [{ id: "a", name: "Project", root: "/work", env: { kind: "local" } }] } };
    if (name === "space:a")
      return { get value() { return { tabs, tabGroups: groups, activeTabId: active(), tabMru: [active()] }; } };
    return name === "settings" ? { value: settings } : {};
  }) as never);
});
afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

async function open() {
  const actions = {
    createTabsSnapshot: () => ({ snapshot: () => ({ tabs: [], version: 1 }) }),
    createRemoteTabActions: () => ({ ...page, newTab: vi.fn(), switchSpace: vi.fn(), allowInput: () => true, launchAgents: vi.fn() }),
    createHeldSpaces: () => undefined,
  };
  render(() => <App tabs={actions as never} registry={{ terminal: () => null }} />);
  await vi.dynamicImportSettled();
  return screen.findByRole("tablist", { name: "Main tabs" });
}
const row = () => document.querySelector<HTMLElement>("[data-card]:not([hidden])")!;
const choose = async (from: HTMLElement, item: string) => {
  fireEvent.contextMenu(from);
  fireEvent.click(await screen.findByRole("menuitem", { name: item }));
};
const asks = (busy: number[]) =>
  page.closeTab.mockImplementation(async (id: number, confirmed: boolean) => {
    if (busy.includes(id) && !confirmed) throw { code: "confirmation_required" };
  });

it("closes a whole main tab on a page after asking", async () => {
  asks([1]);
  const strip = await open();
  await choose(within(strip).getAllByRole("tab")[0], "Close all");
  await waitFor(() => expect(page.closeTab.mock.calls).toEqual([[1, false, true]]));
  fireEvent.click(await screen.findByRole("button", { name: "Close Anyway" }));
  await waitFor(() => expect(page.closeTab.mock.calls.at(-1)).toEqual([1, true, true]));
});

it("closes the other tabs of the row on a page, and asks once for those that run something", async () => {
  asks([3]);
  await open();
  await choose(within(row()).getByRole("tab", { name: "Tab 2" }), "Close other tabs");
  // Tab 4 is another main tab: it stays.
  await waitFor(() => expect(page.closeTab.mock.calls).toEqual([[1, false, false], [3, false, false]]));
  fireEvent.click(await screen.findByRole("button", { name: "Close Anyway" }));
  await waitFor(() => expect(page.closeTab.mock.calls.slice(2)).toEqual([[3, true, false]]));
});

it("closes the tabs to the right on a page, and keeps them on Cancel", async () => {
  asks([3]);
  await open();
  await choose(within(row()).getByRole("tab", { name: "Tab 2" }), "Close tabs to the right");
  fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
  expect(page.closeTab.mock.calls).toEqual([[3, false, false]]);
  await waitFor(() => expect(screen.queryByRole("button", { name: "Close Anyway" })).toBeNull());
});

it("does not ask when the person turned the question off", async () => {
  settings = { confirmCloseRunningTerminal: false };
  asks([1, 2, 3]);
  const strip = await open();
  await choose(within(strip).getAllByRole("tab")[0], "Close all");
  await waitFor(() => expect(page.closeTab.mock.calls).toEqual([[1, true, true]]));
});

it("comes back to the sub tab this page showed, not the desktop's", async () => {
  const strip = await open();
  show(4);
  fireEvent.click(within(strip).getAllByRole("tab")[0], { detail: 0 });
  await waitFor(() => expect(page.focusTab).toHaveBeenCalledWith(2));
});
