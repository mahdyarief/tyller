import {
  commands,
  type Tab_Serialize,
  type TabGroup_Serialize,
} from "@/core/commands";
import { groupStrip, mainTabNames, mainTabs } from "@/features/tabs/groupStrip";
import { findPlaces } from "@/features/tabs/places";
import { TabBar } from "@/features/tabs/TabBar";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@/core/commands", () => ({
  commands: {
    workspaceCommand: vi.fn().mockResolvedValue(null),
    gitWorktreeList: vi.fn().mockRejectedValue(new Error("no repository")),
  },
}));
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const tab = (id: number, cwd: string | null = null, patch = {}) =>
  ({
    id,
    kind: "terminal",
    title: "zsh",
    cold: false,
    blocks: false,
    private: false,
    activeLeafId: id,
    tree: { kind: "leaf", id, slotId: id, cwd },
    cwd,
    customTitle: null,
    ...patch,
  }) as Tab_Serialize;
const file = (id: number, path: string) =>
  ({ id, kind: "editor", title: path.split("/").at(-1), path, cold: false, dirty: false, preview: false, overrideLanguage: null }) as Tab_Serialize;
const names = (tabs: Tab_Serialize[], tabGroups: TabGroup_Serialize[] = []) => {
  const strip = mainTabs(groupStrip({ tabs, tabGroups }), tabs);
  const all = mainTabNames(strip);
  return strip.map(({ id }) => all.get(id));
};

function strip(
  tabs: Tab_Serialize[],
  tabGroups: TabGroup_Serialize[],
  more: object = {},
) {
  const calls = { onClose: vi.fn(), onNewGroup: vi.fn(), onSelectTab: vi.fn() };
  const ui = render(() => (
    <TabBar
      tabs={tabs}
      groups={groupStrip({ tabs, tabGroups })}
      activeId={tabs[0]?.id ?? null}
      spaces={[]}
      spaceId="a"
      {...calls}
      {...more}
    />
  ));
  flush();
  return { ...ui, ...calls };
}

it("makes one entry per main tab, in the order of the strip", () => {
  const group = { tabs: [2, 3], activeTabId: 3 };
  const tabs = [tab(1), tab(2), tab(3), tab(4)];
  expect(groupStrip({ tabs, tabGroups: [group] })).toEqual([
    { tabs: [1], activeTabId: 1 },
    group,
    { tabs: [4], activeTabId: 4 },
  ]);
  expect(groupStrip(undefined)).toEqual([]);
});

it("names main tabs after their folder, their title or their agent", () => {
  expect(
    names(
      [tab(1, "/w/lenovo"), tab(2, "/w/x", { customTitle: "Build" }), tab(3, "/w/lenovo"), file(4, "/w/arsy/a.ts"), tab(5, "/w/y", { customTitle: "job" }), tab(6, "/w/z")],
      [{ tabs: [5], activeTabId: 5, agent: "opencode" }, { tabs: [6], activeTabId: 6, agent: "custom-gone" }],
    ),
  ).toEqual(["lenovo", "Build", "lenovo 2", "arsy", "OpenCode", "z"]);
});

it("keeps a number while the name is shared", () => {
  const same = [tab(11, "/n/app"), tab(12, "/n/app"), tab(13, "/n/app")];
  expect(names(same)).toEqual(["app", "app 2", "app 3"]);
  expect(names([same[2], same[1]])).toEqual(["app 3", "app 2"]);
  expect(names([same[2]])).toEqual(["app"]);
});

it("tells different folders of one name apart by their path", () => {
  expect(names([tab(21, "/a/app"), tab(22, "/b/app")])).toEqual(["a/app", "b/app"]);
});

it("names a folder inside a project after the project", async () => {
  vi.useFakeTimers();
  try {
    vi.mocked(commands.gitWorktreeList).mockResolvedValueOnce([
      { path: "/p/harbor", branch: "main", bare: false, isMain: true },
    ] as never);
    findPlaces(["/p/harbor/web/src"], undefined);
    await vi.runAllTimersAsync();
    flush();
    expect(names([tab(31, "/p/harbor/web/src")])).toEqual(["harbor"]);
  } finally {
    vi.useRealTimers();
  }
});

it("brings up the sub tab in use, asks for a main tab with + and has no menu there", () => {
  const ui = strip(
    [tab(1, "/one"), tab(2, "/two"), tab(3, "/two")],
    [{ tabs: [2, 3], activeTabId: 3 }],
  );
  expect(ui.getAllByRole("tab")).toHaveLength(2);
  fireEvent.click(ui.getByRole("tab", { name: "two" }));
  expect(ui.onSelectTab).toHaveBeenCalledExactlyOnceWith(3);
  const plus = ui.getByRole("button", { name: "New main tab" });
  expect(plus.hasAttribute("aria-haspopup")).toBe(false);
  fireEvent.click(plus);
  expect(ui.onNewGroup).toHaveBeenCalledOnce();
  expect(screen.queryByRole("menu")).toBeNull();
  expect(ui.container.innerHTML).not.toMatch(/title="[^"]*workspace/i);
});

it("marks the main tab in front by any of its sub tabs", () => {
  const ui = strip([tab(1, "/one"), tab(2, "/two"), tab(3, "/two")], [{ tabs: [2, 3], activeTabId: 3 }], { activeId: 3 });
  expect(ui.getByRole("tab", { selected: true }).textContent).toBe("two");
});

it("closes a lone main tab by × or middle press, one with sub tabs by neither", () => {
  const ui = strip([tab(1, "/one"), tab(2, "/two"), tab(3, "/two")], [{ tabs: [2, 3], activeTabId: 2 }]);
  expect(ui.getAllByRole("button", { name: "Close tab" })).toHaveLength(1);
  fireEvent.mouseDown(ui.getByRole("tab", { name: "two" }), { button: 1 });
  expect(ui.onClose).not.toHaveBeenCalled();
  fireEvent.mouseUp(window, { button: 1 });
  fireEvent.mouseDown(ui.getByRole("tab", { name: "one" }), { button: 1 });
  expect(ui.onClose).toHaveBeenCalledExactlyOnceWith({ kind: "tab", tabId: 1 });
  fireEvent.mouseUp(window, { button: 1 });
});

it("renames a main tab and closes all of it", async () => {
  const ui = strip([tab(1, "/one"), tab(2, "/two"), tab(3, "/two")], [{ tabs: [2, 3], activeTabId: 3 }]);
  const two = ui.getByRole("tab", { name: "two" });
  fireEvent.contextMenu(two);
  flush();
  expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Rename", "Close all"]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Close all" }));
  flush();
  expect(ui.onClose).toHaveBeenCalledExactlyOnceWith({ kind: "group", tabId: 2 });
  fireEvent.contextMenu(two);
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Rename" }));
  flush();
  const input = ui.getByRole("textbox") as HTMLInputElement;
  input.value = "Build";
  fireEvent.keyDown(input, { key: "Enter" });
  expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({ kind: "renameTab", tabId: 2, title: "Build" });
});

it("does not offer to empty the Space, nor to rename an agent's main tab", async () => {
  const ui = strip([tab(1), tab(2)], [{ tabs: [1, 2], activeTabId: 1, agent: "codex" }]);
  fireEvent.contextMenu(ui.getByRole("tab", { name: "Codex" }));
  flush();
  const items = (await screen.findAllByRole("menuitem")) as HTMLButtonElement[];
  expect(items.map((item) => [item.textContent, item.disabled])).toEqual([["Close all", true]]);
});

it("reorders main tabs by a gap counted over main tabs", () => {
  const ui = strip([tab(1, "/one"), tab(2, "/one"), tab(3, "/three"), tab(4, "/four")], [{ tabs: [1, 2], activeTabId: 2 }]);
  ui.container.querySelectorAll("[data-tab-id]").forEach((cell, index) => {
    vi.spyOn(cell, "getBoundingClientRect").mockReturnValue(new DOMRect(index * 100, 0, 100, 28));
  });
  const one = ui.getByRole("tab", { name: "one" });
  fireEvent.pointerDown(one, { button: 0, pointerId: 1, clientX: 10 });
  fireEvent.pointerMove(one, { pointerId: 1, clientX: 185 });
  fireEvent.pointerUp(one, { button: 0, pointerId: 1, clientX: 185 });
  expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({ kind: "reorderWorkspaceByGap", tabId: 1, gap: 2 });
});

it("shows on the main tab that an agent in a hidden sub tab waits", () => {
  const entity = (activity: string) => ({ a: { tabId: 3, ptyId: 1, leafId: 3, activity, session: null, managed: null } });
  const [agents, setAgents] = createSignal(entity("attention"));
  const tabs = [tab(1, "/one"), tab(2, "/two"), tab(3, "/two")];
  const ui = render(() => (
    <TabBar tabs={tabs} groups={groupStrip({ tabs, tabGroups: [{ tabs: [2, 3], activeTabId: 2 }] })} activeId={1} spaces={[]} spaceId="a" onClose={vi.fn()} agents={agents() as never} />
  ));
  flush();
  expect(ui.getByLabelText("Agent needs attention").closest("[data-tab-id]")?.getAttribute("data-tab-id")).toBe("2");
  setAgents(entity("working"));
  flush();
  expect(ui.queryByLabelText("Agent needs attention")).toBeNull();
});

it("places a dragged sub tab beside its neighbour and closes any kind from the menu", async () => {
  const place = vi.fn();
  const onClose = vi.fn();
  const cards = { many: false, total: 5, canSplit: true, place, dragOver: () => false } as never;
  const ui = render(() => (
    <TabBar tabs={[tab(3, "/x"), file(4, "/x/a.ts")]} activeId={3} spaces={[]} spaceId="a" cards={cards} onClose={onClose} />
  ));
  flush();
  ui.container.querySelectorAll("[data-tab-id]").forEach((cell, index) => {
    vi.spyOn(cell, "getBoundingClientRect").mockReturnValue(new DOMRect(index * 100, 0, 100, 28));
  });
  const row = ui.getByRole("tablist").parentElement?.parentElement as HTMLElement;
  vi.spyOn(row, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 300, 28));
  const first = ui.getByRole("tab", { name: "x" });
  fireEvent.pointerDown(first, { button: 0, pointerId: 1, clientX: 10 });
  fireEvent.pointerMove(first, { pointerId: 1, clientX: 185 });
  fireEvent.pointerUp(first, { button: 0, pointerId: 1, clientX: 185 });
  expect(place).toHaveBeenCalledExactlyOnceWith(3, 4, "after");
  expect(commands.workspaceCommand).not.toHaveBeenCalled();
  fireEvent.contextMenu(ui.getByRole("tab", { name: "a.ts" }));
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Close" }));
  expect(onClose).toHaveBeenCalledExactlyOnceWith({ kind: "tab", tabId: 4 });
});
