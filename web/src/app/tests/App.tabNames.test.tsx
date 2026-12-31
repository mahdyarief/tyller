import { createAppPanes } from "@/app/AppPanes";
import type { AppAgentActions } from "@/app/appAgentActions";
import type { Tab_Serialize } from "@/core/commands";
import WorkspaceAgents from "@/features/sidebar/WorkspaceAgents";
import { cardTabNames, groupStrip, TabBar } from "@/features/tabs";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@/core/commands", async (original) => ({
  ...(await original<typeof import("@/core/commands")>()),
  commands: { gitWorktreeList: vi.fn().mockResolvedValue([]) },
}));

afterEach(cleanup);

function topLabels(tabs: Tab_Serialize[]) {
  const ui = render(() => (
    <TabBar
      groups={groupStrip({ tabs })}
      tabs={tabs}
      activeId={tabs[0].id}
      spaces={[]}
      spaceId="example"
      onClose={vi.fn()}
    />
  ));
  flush();
  return ui.getAllByRole("tab").map((button) => button.textContent);
}

type Terminal = Extract<Tab_Serialize, { kind: "terminal" }>;
function tab(
  id: number,
  cwd: string | null,
  extra: Partial<Terminal> = {},
): Terminal {
  return {
    kind: "terminal",
    id,
    title: "shell",
    customTitle: null,
    cold: false,
    blocks: false,
    private: false,
    activeLeafId: id,
    cwd,
    tree: { kind: "leaf", id, cwd, slotId: id },
    ...extra,
  };
}

it("distinguishes tabs across two cards, keeps other groups out and edits only the base name", async () => {
  const [tabs, update] = createSignal([
    tab(11, "/home"),
    tab(12, "/home"),
    tab(13, "/home", { customTitle: "Logs" }),
    tab(14, "/other/Logs"),
    tab(15, "/other/home"),
  ]);
  const focusTab = vi.fn();
  const app = {
    shownView: () => ({
      tabs: tabs(),
      tabGroups: [{ tabs: [11, 12, 13], activeTabId: 11 }],
    }),
    shownTabId: () => 11,
    meta: () => ({ id: "example" }),
    space: () => ({ tabs: tabs() }),
    workspace: () => ({ spaces: [] }),
    cards: { many: () => true, rect: () => undefined, layout: () => undefined },
    drawerMode: () => false,
    setDrawer: vi.fn(),
    focusTab,
    shells: () => [],
    openable: () => undefined,
    root: () => "/home",
    requestClose: vi.fn(),
  } as unknown as AppAgentActions;
  render(() => {
    const { tabBar } = createAppPanes(app);
    const row = (ids: number[]) =>
      tabBar({
        tabs: () => tabs().filter((t) => ids.includes(t.id)),
        active: () => ids[0],
        compact: () => false,
      });
    return (
      <>
        {row([11, 13])}
        {row([12])}
      </>
    );
  });
  flush();
  const first = screen.getByRole("tab", { name: "home #11" });
  expect(screen.getByRole("tab", { name: "home #12" }).title).toBe("home #12");
  expect(screen.getAllByRole("tablist")).toHaveLength(2);
  fireEvent.keyDown(first, { key: "ArrowRight" });
  expect(focusTab).toHaveBeenCalledWith(13);
  expect(document.activeElement).toBe(
    screen.getByRole("tab", { name: "Logs" }),
  );
  fireEvent.contextMenu(first);
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Rename" }));
  flush();
  const input = screen.getByRole("textbox", {
    name: "Rename tab",
  }) as HTMLInputElement;
  expect(input.value).toBe("home");
  input.focus();
  fireEvent.keyDown(input, { key: "Escape" });
  flush();
  await Promise.resolve();
  expect(document.activeElement).toBe(
    screen.getByRole("tab", { name: "home #11" }),
  );
  update((list) =>
    list.map((t) => (t.id === 12 ? { ...t, customTitle: "Build" } : t)),
  );
  flush();
  expect(screen.getByRole("tab", { name: "home" })).toBeTruthy();
  expect(screen.getByRole("tab", { name: "Build" })).toBeTruthy();
});

it("uses short folder context then shell basenames, with stable IDs through reordering", () => {
  const all = [
    tab(1, "/root/api/src"),
    tab(2, "C:\\dev\\ui\\src"),
    tab(3, "/home", { shell: "/bin/zsh" }),
    tab(4, "/home", { shell: "C:\\sys\\pwsh.exe" }),
    tab(5, "/home", { shell: "/bin/zsh" }),
  ];
  const labels = cardTabNames(all);
  expect([...labels.values()]).toEqual([
    "api/src",
    "ui/src",
    "home · zsh #3",
    "home · pwsh.exe",
    "home · zsh #5",
  ]);
  expect(cardTabNames([...all].reverse())).toEqual(labels);
  expect([...cardTabNames([all[0]]).values()]).toEqual(["src"]);
});

it("uses the active leaf folder when the tab still reports the starting folder", () => {
  const all = [
    tab(21, "/home", {
      tree: { kind: "leaf", id: 21, slotId: 21, cwd: "/work/api" },
    }),
    tab(22, "/home", {
      tree: { kind: "leaf", id: 22, slotId: 22, cwd: "/work/web" },
    }),
  ];
  expect([...cardTabNames(all).values()]).toEqual(["home · api", "home · web"]);
});

it("keeps deliberate duplicates and reserves names that look like generated numbers", () => {
  const all = [
    tab(41, "/home", { customTitle: "home" }),
    tab(42, "/home", { customTitle: "home" }),
    tab(43, "/home"),
    tab(44, "/home", { customTitle: "home 2" }),
    tab(45, "/home", { customTitle: "home #43" }),
  ];
  expect([...cardTabNames(all).values()]).toEqual([
    "home",
    "home",
    "home #43.2",
    "home 2",
    "home #43",
  ]);
  expect(topLabels(all)).toEqual([
    "home",
    "home",
    "home 3",
    "home 2",
    "home #43",
  ]);
});

it("never expands to a full path or shares private folders or shell arguments", () => {
  const all = [
    tab(61, "/hidden/a/common/app", { shell: "/bin/sh --token=hidden" }),
    tab(62, "/hidden/b/common/app", { shell: "node /hidden.js" }),
    tab(63, "/hidden", { private: true, shell: "/bin/hidden" }),
    tab(64, "/hidden", { private: true }),
    tab(65, null, { title: "node --token hidden" }),
    tab(66, null, { title: "node hidden" }),
  ];
  for (const names of [topLabels(all), cardTabNames(all)]) {
    expect(new Set(names.values()).size).toBe(all.length);
    expect([...names.values()].join(" ")).not.toMatch(
      /hidden|common|token|node|bin/,
    );
  }
});

it("uses the same safe tab IDs in both strips and the sidebar without a folder", () => {
  const title = "node --token hidden";
  const tabs = [
    tab(71, null, { title }),
    tab(72, null, { title }),
    tab(73, null, { title, customTitle: "My notes" }),
    tab(74, null, { title: "" }),
    tab(75, null, { title: "zsh" }),
  ];
  const expected = ["Tab 71", "Tab 72", "My notes", "Tab 74", "zsh"];
  const open = vi.fn();
  const ui = render(() => (
    <WorkspaceAgents
      spaceId="example"
      name="Example"
      tabs={tabs}
      remoteTabs={tabs.map(({ id, kind, title }) => ({
        window: "main",
        spaceId: "example",
        id,
        kind,
        title,
        agent: { kind: "codex", state: "working" },
      }))}
      open={open}
    />
  ));
  for (const [index, name] of expected.entries()) {
    const label = `${name}, Codex, running`;
    const row = ui.getByRole("button", { name: label });
    expect(row.title).toBe(label);
    fireEvent.click(row);
    expect(open).toHaveBeenLastCalledWith(tabs[index].id, undefined);
  }
  expect(topLabels(tabs)).toEqual(expected);
  expect([...cardTabNames(tabs).values()]).toEqual(expected);
  expect(document.body.innerHTML).not.toContain("node --token hidden");
});

it("uses the original short card label only in phone layout and keeps the full accessible name", () => {
  const [phone, resize] = createSignal(false);
  const tabs = [tab(81, "/home"), tab(82, "/home")];
  const view = render(() => (
    <TabBar
      tabs={tabs}
      compact={phone()}
      activeId={81}
      spaces={[]}
      spaceId="example"
      onClose={vi.fn()}
    />
  ));
  flush();
  const active = view.getByRole("tab", { name: "home #81" });
  expect(active.textContent).toBe("home #81");
  resize(true);
  flush();
  expect(view.getByRole("tab", { name: "home #81" })).toBe(active);
  expect(active.textContent).toBe("home");
  expect(active.title).toBe("home #81");
  expect(view.getByRole("tab", { name: "home #82" }).title).toBe("home #82");
  resize(false);
  flush();
  expect(active.textContent).toBe("home #81");
  expect(active.getAttribute("aria-selected")).toBe("true");
});
