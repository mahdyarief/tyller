import { readFileSync } from "node:fs";
import { commands, type Tab_Serialize } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { TabBar } from "@/features/tabs/TabBar";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@/core/commands", () => ({
  commands: { workspaceCommand: vi.fn().mockResolvedValue(null) },
}));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function terminal(id: number, title: string): Tab_Serialize {
  return {
    id,
    title,
    kind: "terminal",
    cold: false,
    blocks: false,
    private: false,
    activeLeafId: id,
    tree: { kind: "leaf", id, slotId: id, cwd: null },
    cwd: null,
    customTitle: null,
  };
}

it("dispatches selection, rename, pin and close while rendering authoritative updates", async () => {
  const [tabs, setTabs] = createSignal<Tab_Serialize[]>([
    terminal(1, "Shell"),
    {
      id: 2,
      title: "file.ts",
      cold: false,
      kind: "editor",
      path: "/file.ts",
      dirty: true,
      preview: true,
      overrideLanguage: null,
    },
  ]);
  const [active, setActive] = createSignal(1);
  const onClose = vi.fn();
  const ui = render(() => (
    <TabBar
      tabs={tabs()}
      activeId={active()}
      spaces={[]}
      spaceId="a"
      onClose={onClose}
    />
  ));
  flush();
  const editor = ui.getByRole("tab", { name: /file.ts/ });
  fireEvent.click(editor);
  expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
    kind: "focusTab",
    tabId: 2,
  });
  expect(editor.getAttribute("aria-selected")).toBe("false");
  setActive(2);
  flush();
  expect(editor.getAttribute("aria-selected")).toBe("true");
  fireEvent.click(ui.getByRole("button", { name: "Editor language" }));
  flush();
  fireEvent.click(
    await screen.findByRole("menuitemradio", { name: /Auto Detect/ }),
  );
  flush();
  expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
    kind: "setOverrideLanguage",
    tabId: 2,
    language: null,
  });
  fireEvent.click(ui.getByRole("button", { name: "Editor language" }));
  flush();
  expect(screen.queryByRole("menuitemradio", { name: "Luau" })).toBeNull();
  fireEvent.click(
    await screen.findByRole("menuitem", { name: /All languages/ }),
  );
  flush();
  fireEvent.click(await screen.findByRole("menuitemradio", { name: "Luau" }));
  flush();
  expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
    kind: "setOverrideLanguage",
    tabId: 2,
    language: "luau",
  });
  fireEvent.dblClick(editor);
  expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
    kind: "pinTab",
    tabId: 2,
  });

  fireEvent.contextMenu(ui.getByRole("tab", { name: "Shell" }));
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Rename" }));
  flush();
  const input = ui.getByRole("textbox", {
    name: "Rename tab",
  }) as HTMLInputElement;
  input.value = "Build";
  fireEvent.keyDown(input, { key: "Enter" });
  flush();
  expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
    kind: "renameTab",
    tabId: 1,
    title: "Build",
  });
  expect(ui.getByRole("tab", { name: "Shell" })).toBeDefined();
  setTabs(([first, second]) => [{ ...first, title: "Build" }, second]);
  flush();
  expect(ui.getByRole("tab", { name: "Build" })).toBeDefined();
  fireEvent.click(ui.getAllByRole("button", { name: "Close tab" })[0]);
  expect(onClose).toHaveBeenCalledExactlyOnceWith({ kind: "tab", tabId: 1 });
});

it("closes a background tab on middle press without activating it or closing twice", () => {
  const onClose = vi.fn();
  const ui = render(() => (
    <TabBar
      tabs={[terminal(1, "One"), terminal(2, "Two")]}
      activeId={1}
      spaces={[]}
      spaceId="a"
      onClose={onClose}
    />
  ));
  const tab = ui.getByRole("tab", { name: "Two" });
  fireEvent.mouseDown(tab, { button: 0 });
  fireEvent.mouseDown(tab, { button: 2 });
  expect(onClose).not.toHaveBeenCalled();

  fireEvent.pointerDown(tab, { button: 1, pointerId: 1 });
  expect(fireEvent.mouseDown(tab, { button: 1 })).toBe(false);
  expect(onClose).toHaveBeenCalledExactlyOnceWith({ kind: "tab", tabId: 2 });
  fireEvent.pointerUp(tab, { button: 1, pointerId: 1 });
  fireEvent(tab, new MouseEvent("auxclick", { bubbles: true, button: 1 }));
  expect(onClose).toHaveBeenCalledOnce();
  expect(commands.workspaceCommand).not.toHaveBeenCalled();
});

it("uses the same last-tab rule for middle press and the close button", () => {
  const [tabs, setTabs] = createSignal<Tab_Serialize[]>([terminal(1, "One")]);
  const onClose = vi.fn();
  const ui = render(() => (
    <TabBar
      tabs={tabs()}
      activeId={1}
      spaces={[]}
      spaceId="a"
      onClose={onClose}
    />
  ));
  expect(fireEvent.mouseDown(ui.getByRole("tab"), { button: 1 })).toBe(false);
  expect(onClose).not.toHaveBeenCalled();
  setTabs([
    {
      id: 1,
      kind: "git-history",
      title: "History",
      repoRoot: "/work",
      cold: false,
    },
  ]);
  flush();
  fireEvent.mouseDown(ui.getByRole("tab"), { button: 1 });
  expect(onClose).toHaveBeenCalledExactlyOnceWith({ kind: "tab", tabId: 1 });
});

it("commits the insertion gap only for a completed tab drag", () => {
  const ui = render(() => (
    <TabBar
      tabs={[terminal(1, "One"), terminal(2, "Two")]}
      activeId={1}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
    />
  ));
  flush();
  const tab = ui.getByRole("tab", { name: "One" });
  const cells = ui.container.querySelectorAll("[data-tab-id]");
  cells.forEach((cell, index) => {
    vi.spyOn(cell, "getBoundingClientRect").mockReturnValue(
      new DOMRect(index * 100, 0, 100, 25),
    );
  });
  fireEvent.pointerDown(tab, { button: 0, pointerId: 1, clientX: 10 });
  fireEvent.pointerMove(tab, { pointerId: 1, clientX: 185 });
  flush();
  expect(commands.workspaceCommand).not.toHaveBeenCalled();
  fireEvent.pointerCancel(tab, { pointerId: 1 });
  expect(commands.workspaceCommand).not.toHaveBeenCalled();
  fireEvent.pointerDown(tab, { button: 0, pointerId: 2, clientX: 10 });
  fireEvent.pointerMove(tab, { pointerId: 2, clientX: 185 });
  fireEvent.pointerMove(tab, { pointerId: 2, clientX: 125 });
  fireEvent.pointerUp(tab, { button: 0, pointerId: 2, clientX: 185 });
  expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({
    kind: "reorderTabByGap",
    tabId: 1,
    gap: 2,
  });
});

it("keeps the tab in front in view when the strip and its tabs get narrower", () => {
  let resized = () => {};
  vi.stubGlobal("ResizeObserver", class {
    constructor(run: () => void) { resized = run; }
    observe() {} unobserve() {} disconnect() {}
  });
  const ui = render(() => (
    <TabBar tabs={[terminal(1, "One"), terminal(2, "Two")]} activeId={2} spaces={[]} spaceId="a" onClose={vi.fn()} />
  ));
  // As on a phone: a tab is as wide as the strip lets it be.
  let width = 80;
  const cell = ui.container.querySelector<HTMLElement>('[data-tab-id="2"]')!;
  const strip = ui.getByRole("tablist").parentElement?.parentElement as HTMLElement;
  Object.defineProperties(cell, { offsetLeft: { get: () => width }, offsetWidth: { get: () => width } });
  Object.defineProperty(strip, "clientWidth", { get: () => width });
  const scrolled = vi.fn(() => { strip.scrollLeft = width; });
  cell.scrollIntoView = scrolled;
  flush();
  strip.scrollLeft = 80;
  resized();
  scrolled.mockClear();
  width = 40;
  resized();
  expect(scrolled).toHaveBeenCalledOnce();
  // A person who scrolled it away keeps their place.
  strip.scrollLeft = 0;
  fireEvent.scroll(strip);
  width = 30;
  resized();
  expect(scrolled).toHaveBeenCalledOnce();
  vi.unstubAllGlobals();
});

it("offers to join cards only where the app allows it", () => {
  const cards = {
    many: false, total: 2, canSplit: false, use: async () => {}, split: vi.fn(), toNextCard: vi.fn(),
    place: vi.fn(), dragOver: vi.fn(() => false), dropAt: vi.fn(() => false),
  };
  const join = vi.fn();
  for (const given of [undefined, join]) {
    const ui = render(() => (
      <TabBar tabs={[terminal(1, "One"), terminal(2, "Two")]} activeId={1} spaces={[]} spaceId="a" cards={{ ...cards, join: given }} onClose={vi.fn()} />
    ));
    flush();
    fireEvent.contextMenu(ui.getByRole("tab", { name: "Two" }));
    flush();
    const item = screen.queryByRole("menuitem", { name: "Join cards" });
    expect(!!item).toBe(!!given);
    if (item) fireEvent.click(item);
    ui.unmount();
  }
  expect(join).toHaveBeenCalledExactlyOnceWith(2);
});

it("moves a tab within its card or drops it on another one", () => {
  const cards = {
    many: true, total: 3, canSplit: true, use: async () => {}, split: vi.fn(), toNextCard: vi.fn(),
    place: vi.fn(), dragOver: vi.fn((_: number, point?: object) => !!point), dropAt: vi.fn(() => true),
  };
  const ui = render(() => (
    <TabBar
      tabs={[terminal(1, "One"), terminal(2, "Two")]}
      activeId={1}
      spaces={[]}
      spaceId="a"
      cards={cards}
      onClose={vi.fn()}
    />
  ));
  flush();
  const tab = ui.getByRole("tab", { name: "One" });
  const strip = ui.getByRole("tablist").parentElement?.parentElement as HTMLElement;
  vi.spyOn(strip, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 300, 28));
  ui.container.querySelectorAll("[data-tab-id]").forEach((cell, index) => {
    vi.spyOn(cell, "getBoundingClientRect").mockReturnValue(new DOMRect(index * 100, 0, 100, 28));
  });
  const drag = (x: number, y: number) => {
    fireEvent.pointerDown(tab, { button: 0, pointerId: 1, clientX: 10, clientY: 10 });
    fireEvent.pointerMove(tab, { pointerId: 1, clientX: x, clientY: y });
    fireEvent.pointerUp(tab, { button: 0, pointerId: 1, clientX: x, clientY: y });
  };
  drag(185, 10);
  expect(cards.place).toHaveBeenCalledExactlyOnceWith(1, 2, "after");
  expect(cards.dropAt).not.toHaveBeenCalled();
  drag(12, 200);
  expect(cards.dropAt).toHaveBeenCalledExactlyOnceWith(1, { x: 12, y: 200 });
  expect(cards.dragOver).toHaveBeenLastCalledWith(1);
  expect(cards.place).toHaveBeenCalledOnce();
  expect(commands.workspaceCommand).not.toHaveBeenCalled();
});

it("closes the only tab of a card on middle press and keeps its release from pasting", () => {
  const onClose = vi.fn();
  const cards = { many: true, total: 2, canSplit: true, use: vi.fn() };
  const ui = render(() => (
    <TabBar tabs={[terminal(1, "One")]} activeId={1} spaces={[]} spaceId="a" cards={cards as never} onClose={onClose} />
  ));
  expect(fireEvent.mouseDown(ui.getByRole("tab"), { button: 1 })).toBe(false);
  expect(onClose).toHaveBeenCalledExactlyOnceWith({ kind: "tab", tabId: 1 });
  expect(cards.use).not.toHaveBeenCalled();
  // The card is gone by now: the release lands on whatever took its place.
  expect(fireEvent.mouseUp(document.body, { button: 1 })).toBe(false);
  expect(fireEvent.mouseUp(document.body, { button: 1 })).toBe(true);
});

it("uses the card before a new tab opens in it", async () => {
  const steps: string[] = [];
  const cards = { many: true, total: 2, canSplit: true, use: async () => void steps.push("use") } as never;
  const ui = render(() => (
    <TabBar tabs={[terminal(1, "One")]} activeId={1} spaces={[]} spaceId="a" cards={cards} onClose={vi.fn()} onNewEditor={() => steps.push("editor")} />
  ));
  flush();
  fireEvent.click(ui.getByRole("button", { name: "New tab" }));
  flush();
  expect(steps).toEqual([]);
  await vi.dynamicImportSettled();
  fireEvent.click(await screen.findByRole("menuitem", { name: /^Editor/ }));
  await vi.waitFor(() => expect(steps).toEqual(["use", "editor"]));
});

it("can close the only tab of a card while the Space has others", () => {
  const onClose = vi.fn();
  const cards = { many: true, total: 2, canSplit: false } as never;
  const ui = render(() => (
    <TabBar tabs={[terminal(1, "One")]} activeId={1} spaces={[]} spaceId="a" cards={cards} onClose={onClose} />
  ));
  flush();
  fireEvent.click(ui.getByRole("button", { name: "Close tab" }));
  expect(onClose).toHaveBeenCalledWith({ kind: "tab", tabId: 1 });
});

it("rounds the hover of a main tab like its active pill and keeps sub tabs square", () => {
  const tabs = [terminal(1, "One"), terminal(2, "Two")];
  const groups = tabs.map(({ id }) => ({ id, tabs: [id], activeTabId: id })) as never;
  for (const [strip, rounded] of [[groups, true], [undefined, false]] as const) {
    const ui = render(() => (
      <TabBar tabs={tabs} groups={strip} activeId={1} spaces={[]} spaceId="a" onClose={vi.fn()} />
    ));
    flush();
    const pill = ui.container.querySelector("[data-tab-pill]");
    const idle = ui.container.querySelector('[data-tab-id="2"]');
    expect(idle?.className).toContain("hover:bg-koma-hover");
    for (const part of [pill, idle, idle?.querySelector('[role="tab"]')])
      expect(part?.classList.contains("rounded-md")).toBe(rounded);
    ui.unmount();
  }
});

it("shows the small close button on hover or keyboard focus, also in the active tab", () => {
  const ui = render(() => (
    <TabBar tabs={[terminal(1, "One"), terminal(2, "Two")]} activeId={1} spaces={[]} spaceId="a" onClose={vi.fn()} />
  ));
  flush();
  const classes = ui.getAllByRole("button", { name: "Close tab" }).map((close) => close.className);
  expect(classes).toHaveLength(2);
  expect(classes[0]).toBe(classes[1]);
  expect(classes[0]).toMatch(/(^| )opacity-0 .*group-hover:opacity-60 group-has-focus-visible:opacity-60/);
  expect(classes[0]).not.toMatch(/bg-|hidden/);
  const css = readFileSync(`${import.meta.dirname}/../../../app/styles/mobile.css`, "utf8");
  // The first tap on a hidden x must not close the tab.
  expect(css).toMatch(/@media \(any-pointer: coarse\)\s*\{\s*\[data-tab-close\]\s*\{\s*visibility: hidden;[^}]*visibility 0s 100ms/);
  expect(css).toMatch(/@media not all and \(any-hover: hover\)[^{]*\{\s*\[data-tab-id\] > \[data-tab-close\]/);
  expect(css).toMatch(/:not\(\[data-tab-active\]\) > \[data-tab-close\]\s*\{\s*display: none/);
});

it("keeps a short press on its original tab through unrelated pointer events", () => {
  const ui = render(() => (
    <TabBar
      tabs={[terminal(1, "One"), terminal(2, "Two")]}
      activeId={1}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
    />
  ));
  flush();
  const first = ui.getByRole("tab", { name: "One" });
  const original = ui.getByRole("tab", { name: "Two" });
  fireEvent.pointerDown(original, { button: 0, pointerId: 1, clientX: 100 });
  fireEvent.pointerMove(original, { pointerId: 1, clientX: 93 });
  fireEvent.pointerDown(first, { button: 0, pointerId: 2, clientX: 20 });
  fireEvent.pointerUp(first, { button: 0, pointerId: 2, clientX: 20 });
  fireEvent.pointerUp(original, { button: 2, pointerId: 1, clientX: 93 });
  expect(commands.workspaceCommand).not.toHaveBeenCalled();
  fireEvent.pointerUp(first, { button: 0, pointerId: 1, clientX: 93 });
  expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({
    kind: "focusTab",
    tabId: 2,
  });
});

it("cleans up an active drag when its tab disappears", () => {
  const [tabs, setTabs] = createSignal([
    terminal(1, "One"),
    terminal(2, "Two"),
  ]);
  const ui = render(() => (
    <TabBar
      tabs={tabs()}
      activeId={1}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
    />
  ));
  flush();
  const tab = ui.getByRole("tab", { name: "One" });
  const { style } = document.body;
  const previous = style.userSelect;
  style.userSelect = "text";
  try {
    fireEvent.pointerDown(tab, { button: 0, pointerId: 1, clientX: 10 });
    fireEvent.pointerMove(tab, { pointerId: 1, clientX: 18 });
    expect(style.userSelect).toBe("none");
    setTabs((current) => current.slice(1));
    flush();
    expect(style.userSelect).toBe("text");
    const remaining = ui.getByRole("tab", { name: "Two" });
    fireEvent.pointerDown(remaining, { button: 0, pointerId: 2, clientX: 10 });
    fireEvent.pointerUp(remaining, { button: 0, pointerId: 2, clientX: 10 });
    expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({
      kind: "focusTab",
      tabId: 2,
    });
  } finally {
    ui.unmount();
    style.userSelect = previous;
  }
});

it("displays attention and completion projected by the agent topic", () => {
  const [attention, setAttention] = createSignal(true);
  const ui = render(() => (
    <TabBar
      tabs={[terminal(1, "Shell")]}
      activeId={1}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
      agents={{
        a: {
          tabId: 1,
          ptyId: 2,
          leafId: 3,
          activity: attention() ? "attention" : "finished",
          session: null,
          managed: null,
        },
      }}
    />
  ));
  expect(ui.getByLabelText("Agent needs attention")).toBeDefined();
  setAttention(false);
  flush();
  expect(ui.getByLabelText("Agent finished")).toBeDefined();
});

it("says in the tab when an agent without hooks is quiet", () => {
  const [quietSince, setQuiet] = createSignal<number | null>(null);
  const ui = render(() => (
    <TabBar
      tabs={[terminal(1, "Shell")]}
      activeId={1}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
      agents={
        {
          a: {
            tabId: 1,
            ptyId: 2,
            leafId: 3,
            activity: "idle",
            session: {
              agent: "freebuff",
              state: "starting",
              quietSince: quietSince(),
            },
            managed: null,
          },
        } as never
      }
    />
  ));
  expect(ui.queryByLabelText("Freebuff is quiet")).toBeNull();
  setQuiet(5);
  flush();
  expect(ui.getByLabelText("Freebuff is quiet")).toBeDefined();
  setQuiet(null);
  flush();
  expect(ui.queryByLabelText("Freebuff is quiet")).toBeNull();
});

it("matches the context close menu for terminals and editors", async () => {
  const onClose = vi.fn();
  const ui = render(() => (
    <TabBar
      tabs={[
        terminal(1, "Shell"),
        {
          id: 2,
          title: "file.ts",
          cold: false,
          kind: "editor",
          path: "/file.ts",
          dirty: false,
          preview: false,
          overrideLanguage: null,
        },
      ]}
      activeId={1}
      spaces={[]}
      spaceId="a"
      onClose={onClose}
    />
  ));
  const shell = ui.getByRole("tab", { name: "Shell" });
  fireEvent.keyDown(shell, { key: "F10", shiftKey: true });
  flush();
  expect(
    (await screen.findAllByRole("menuitem")).map((item) => item.textContent),
  ).toEqual(["Rename", "Close", "Close tabs to the right", "Close other tabs"]);
  expect(screen.getAllByRole("separator")).toHaveLength(1);
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Close tabs to the right" }),
  );
  flush();
  expect(onClose).toHaveBeenLastCalledWith({
    kind: "tabsToRight",
    anchorId: 1,
  });
  fireEvent.contextMenu(ui.getByRole("tab", { name: "file.ts" }));
  flush();
  expect(
    (
      (await screen.findByRole("menuitem", {
        name: "Close tabs to the right",
      })) as HTMLButtonElement
    ).disabled,
  ).toBe(true);
  expect(screen.queryByRole("menuitem", { name: "Rename" })).toBeNull();
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Close other tabs" }),
  );
  expect(onClose).toHaveBeenLastCalledWith({ kind: "otherTabs", anchorId: 2 });
});

it("returns from the agent launcher and inherits the same terminal cwd as the keyboard shortcut", async () => {
  let back!: () => void;
  const ui = render(() => (
    <TabBar
      tabs={[]}
      activeId={null}
      spaces={[]}
      spaceId="a"
      terminalCwd="/most/recent"
      shortcut={(id) => (id === "tab.new" ? "Ctrl+T" : "")}
      onClose={vi.fn()}
      onLaunchAgents={(restore) => {
        back = restore;
      }}
    />
  ));
  fireEvent.click(ui.getByRole("button", { name: "New tab" }));
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Launch terminal agent" }));
  flush();
  back();
  flush();
  const newTerminal = await screen.findByRole("menuitem", { name: "Terminal" });
  expect(newTerminal.textContent).toContain("Ctrl+T");
  fireEvent.click(newTerminal);
  expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
    kind: "openTab",
    spaceId: "a",
    activate: true,
    tab: {
      kind: "terminal",
      blocks: false,
      private: false,
      cwd: "/most/recent",
    },
  });
});

it("opens the default terminal when the Terminal row is clicked with a submenu", async () => {
  const onPickShell = vi.fn();
  const ui = render(() => (
    <TabBar
      tabs={[]}
      activeId={null}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
      shells={[
        { name: "bash", path: "/bin/bash", integrated: true },
        { name: "sh", path: "/bin/sh", integrated: false },
      ]}
      terminalShell="/bin/bash"
      onPickShell={onPickShell}
    />
  ));
  flush();
  fireEvent.click(ui.getByRole("button", { name: "New tab" }));
  flush();
  const terminal = await screen.findByRole("menuitem", { name: /Terminal/ });
  fireEvent.click(terminal);
  flush();
  expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
    kind: "openTab",
    spaceId: "a",
    activate: true,
    tab: {
      kind: "terminal",
      blocks: false,
      private: false,
      cwd: null,
    },
  });
  expect(onPickShell).not.toHaveBeenCalled();
});

it("opens the default terminal on Enter and Space for the Terminal row", async () => {
  const ui = render(() => (
    <TabBar
      tabs={[]}
      activeId={null}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
      shells={[
        { name: "bash", path: "/bin/bash", integrated: true },
        { name: "sh", path: "/bin/sh", integrated: false },
      ]}
      onPickShell={vi.fn()}
    />
  ));
  flush();
  fireEvent.click(ui.getByRole("button", { name: "New tab" }));
  flush();
  const terminal = await screen.findByRole("menuitem", { name: /Terminal/ });
  terminal.focus();
  fireEvent.keyDown(terminal, { key: "Enter" });
  flush();
  expect(commands.workspaceCommand).toHaveBeenCalled();
  fireEvent.click(ui.getByRole("button", { name: "New tab" }));
  flush();
  const terminal2 = await screen.findByRole("menuitem", { name: /Terminal/ });
  terminal2.focus();
  fireEvent.keyDown(terminal2, { key: " " });
  flush();
  expect(commands.workspaceCommand).toHaveBeenCalled();
});

it("opens the shell list on ArrowRight and marks Default and No blocks", async () => {
  const onPickShell = vi.fn();
  const ui = render(() => (
    <TabBar
      tabs={[]}
      activeId={null}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
      shells={[
        { name: "bash", path: "/bin/bash", integrated: true },
        { name: "sh", path: "/bin/sh", integrated: false },
      ]}
      terminalShell="/bin/bash"
      onPickShell={onPickShell}
    />
  ));
  flush();
  fireEvent.click(ui.getByRole("button", { name: "New tab" }));
  flush();
  const terminal = await screen.findByRole("menuitem", { name: /Terminal/ });
  fireEvent.keyDown(terminal, { key: "ArrowRight" });
  flush();
  const sh = await screen.findByRole("menuitem", { name: /^sh$/ });
  expect(sh.getAttribute("title")).toBe("/bin/sh");
  expect(sh.textContent).toContain("No blocks");
  const bash = await screen.findByRole("menuitem", { name: /bash/ });
  expect(bash.getAttribute("title")).toBe("/bin/bash");
  expect(bash.textContent).toContain("Default");
  fireEvent.click(sh);
  flush();
  expect(onPickShell).toHaveBeenCalledWith("/bin/sh");
});


it("shows the shell list in remote mode and picks the selected shell", async () => {
  setRemoteContext({
    session: { id: "s1", label: "l1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "0123456789abcdef0123456789abcdef",
  });
  try {
    const onPickShell = vi.fn();
    const ui = render(() => (
      <TabBar
        tabs={[]}
        activeId={null}
        spaces={[]}
        spaceId="a"
        onClose={vi.fn()}
        spaceEnv={{ kind: "local" } as any}
        shells={[
          { name: "bash", path: "/bin/bash", integrated: true },
          { name: "zsh", path: "/bin/zsh", integrated: true },
        ]}
        terminalShell="/bin/bash"
        onPickShell={onPickShell}
      />
    ));
    flush();
    fireEvent.click(ui.getByRole("button", { name: "New tab" }));
    flush();
    const terminal = await screen.findByRole("menuitem", { name: "Terminal" });
    fireEvent.keyDown(terminal, { key: "ArrowRight" });
    flush();
    const zsh = await screen.findByRole("menuitem", { name: /zsh/ });
    fireEvent.click(zsh);
    flush();
    expect(onPickShell).toHaveBeenCalledWith("/bin/zsh");
  } finally {
    setRemoteContext(null);
  }
});
it("shows no submenu for a single shell", async () => {
  const ui = render(() => (
    <TabBar
      tabs={[]}
      activeId={null}
      spaces={[]}
      spaceId="a"
      onClose={vi.fn()}
      shells={[{ name: "bash", path: "/bin/bash", integrated: true }]}
      onPickShell={vi.fn()}
    />
  ));
  flush();
  fireEvent.click(ui.getByRole("button", { name: "New tab" }));
  flush();
  const terminal = await screen.findByRole("menuitem", { name: "Terminal" });
  // no submenu arrow: clicking should not open a shell list
  expect(terminal.querySelector('[data-slot="menu-sub-trigger"]')).toBeNull();
});
