import { commands } from "@/core/commands";
import type {
  SpaceView_Serialize,
  Tab_Serialize,
} from "@/core/commands";
import type { PaneContentRegistry } from "@/features/panes/PaneContent";
import type { PaneCapabilities } from "@/features/panes/paneRuntime";
import { ghosttyPtyIdForLeaf } from "@/features/terminal/ghostty/ghosttySession";
import { cleanup, render } from "@solidjs/testing-library";
import { type ComponentProps, createSignal, flush, onSettled } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { TerminalPane } from "../TerminalPane";
import { createTerminalFeature } from "../TerminalFeature";

const { handle, search, drop, shell, blocks, paste, ready } = vi.hoisted(() => ({
  handle: {
    focus: vi.fn(),
    writeAtPrompt: vi.fn(),
    getSelection: vi.fn(),
    scrollToBottom: vi.fn(() => true),
    writeShellKey: vi.fn(),
  },
  search: {
    findNext: vi.fn(),
    findPrevious: vi.fn(),
    clearDecorations: vi.fn(),
  },
  shell: vi.fn(),
  blocks: vi.fn(),
  paste: vi.fn(() => true),
  ready: vi.fn(() => true),
  drop: { target: () => null },
}));
vi.mock("../launchAgentGroup", () => ({
  createAgentGroupLauncher: () => vi.fn(),
}));
vi.mock("../terminalFileDrop", () => ({ createTerminalFileDrop: () => drop }));
vi.mock("@/core/commands", () => ({
  commands: {
    ptySessionShell: shell,
    workspacePane: vi.fn(async () => null),
    workspaceCommand: vi.fn(async () => null),
  },
}));
vi.mock("@/features/terminal/ghostty/ghosttySession", () => ({
  ghosttyPtyIdForLeaf: vi.fn(),
  clearGhosttySession: vi.fn(),
  disposeGhosttySession: vi.fn(),
  ghosttyReadyForText: ready,
  pasteIntoGhosttySession: paste,
}));
vi.mock("@/features/terminal/ghostty/blockSessionRegistry", () => ({
  ghosttyBlocks: blocks,
}));
vi.mock("../TerminalPane", () => ({
  TerminalPane(props: ComponentProps<typeof TerminalPane>) {
    onSettled(() => {
      props.registerHandle?.(props.leafId, handle);
      props.onPty?.(88);
      props.onSearchReady?.(props.leafId, search);
      props.onCwd?.(props.leafId, "/work");
      return () => props.registerHandle?.(props.leafId, null);
    });
    return (
      <button type="button" onClick={() => props.onExit?.(props.leafId, 0)}>
        Exit
      </button>
    );
  },
}));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  ready.mockReturnValue(true);
  vi.useRealTimers();
});

it("routes shell actions to the registered leaf and rechecks focus after looking up its shell", async () => {
  const close = vi.fn();
  const [focused, setFocused] = createSignal(true);
  let capabilities!: PaneCapabilities["terminal"];
  const leaf = { kind: "leaf", id: 12, slotId: null, cwd: "/work" } as const;
  const tab: ComponentProps<
    NonNullable<PaneContentRegistry["terminal"]>
  >["tab"] = {
    kind: "terminal",
    id: 4,
    title: "Shell",
    activeLeafId: leaf.id,
    tree: leaf,
    cwd: null,
    blocks: false,
    cold: false,
    private: false,
    customTitle: null,
  };
  const view = render(() => {
    const feature = createTerminalFeature({
      space: () => undefined,
      spaceId: () => "work",
      environment: () => ({ kind: "local" }),
      close,
      beginEditorNavigation: vi.fn(),
    });
    return (
      <feature.Terminal
        kind="terminal"
        tab={tab}
        leaf={leaf}
        visible
        focused={focused()}
        registerCapabilities={(current) => {
          capabilities = current;
          return () => {};
        }}
      />
    );
  });
  flush();
  capabilities.search?.setQuery("abc");
  expect(search.findNext).toHaveBeenCalledWith(
    "abc",
    expect.objectContaining({ incremental: true }),
  );
  capabilities.search?.setQuery("");
  expect(search.clearDecorations).toHaveBeenCalledOnce();
  expect(commands.workspacePane).toHaveBeenCalledWith(4, {
    kind: "setCwd",
    leafId: 12,
    cwd: "/work",
  });

  expect(capabilities.ptyId).toBe(88);
  vi.mocked(ghosttyPtyIdForLeaf).mockReturnValue(88);
  shell.mockResolvedValue("cmd.exe");
  handle.writeAtPrompt.mockResolvedValue(true);
  await capabilities.cd?.("D:/my project");
  expect(handle.writeAtPrompt).toHaveBeenCalledWith('cd /d "D:/my project"\r');
  expect(handle.focus).toHaveBeenCalledOnce();
  const inflight = capabilities.cd?.("D:/later");
  setFocused(false);
  flush();
  await inflight;
  expect(handle.writeAtPrompt).toHaveBeenCalledTimes(1);
  view.getByRole("button", { name: "Exit" }).click();
  expect(close).toHaveBeenCalledWith({ kind: "exitedLeaf", leafId: 12 });
});

function renderTerminal() {
  const [focused, setFocused] = createSignal(true);
  let capabilities!: PaneCapabilities["terminal"];
  const leaf = { kind: "leaf", id: 12, slotId: null, cwd: "/work" } as const;
  const view = render(() => {
    const feature = createTerminalFeature({
      space: () => undefined,
      spaceId: () => "work",
      environment: () => ({ kind: "local" }),
      close: vi.fn(),
      beginEditorNavigation: vi.fn(),
    });
    return (
      <feature.Terminal
        kind="terminal"
        tab={{
          kind: "terminal",
          id: 4,
          title: "Shell",
          activeLeafId: leaf.id,
          tree: leaf,
          cwd: null,
          blocks: false,
          cold: false,
          private: false,
          customTitle: null,
        }}
        leaf={leaf}
        visible
        focused={focused()}
        registerCapabilities={(registered) => {
          capabilities = registered;
          return () => {};
        }}
      />
    );
  });
  flush();
  return {
    view,
    setFocused,
    insert: (text: string) => capabilities.insertCommand?.(text),
  };
}

it("recalls plain history at the guarded prompt without appending Enter", async () => {
  const { insert } = renderTerminal();
  handle.writeAtPrompt.mockResolvedValue(true);
  insert("git status");
  expect(handle.writeAtPrompt).toHaveBeenCalledWith(
    "git status",
    expect.any(Function),
  );
  await Promise.resolve();
  expect(handle.focus).toHaveBeenCalledOnce();
});

it("inserts multiline history into the block editor without writing to the PTY", () => {
  const paste = vi.fn();
  blocks.mockReturnValue({ getMode: () => "prompt", paste });
  const { insert } = renderTerminal();
  insert("echo first\necho second");
  expect(blocks).toHaveBeenCalledWith(12);
  expect(paste).toHaveBeenCalledWith("echo first\necho second");
  insert("echo first\x1b[201~");
  expect(paste).toHaveBeenCalledOnce();
  expect(handle.writeAtPrompt).not.toHaveBeenCalled();
});

it("rejects plain history containing control bytes without submitting any part", () => {
  const { insert } = renderTerminal();
  insert("echo first\necho second");
  insert("echo first\recho second");
  insert("echo first\x1b[201~");
  insert("echo first\u0085");
  expect(handle.writeAtPrompt).not.toHaveBeenCalled();
});

it("rechecks focus after a slow prompt guard and ignores an unmounted handle", async () => {
  const { insert, setFocused, view } = renderTerminal();
  let release!: () => void;
  const write = vi.fn();
  handle.writeAtPrompt.mockImplementation(
    (_text, stillFocused) =>
      new Promise<boolean>((resolve) => {
        release = () => {
          if (stillFocused()) write();
          resolve(stillFocused());
        };
      }),
  );
  insert("git status");
  setFocused(false);
  flush();
  release();
  await Promise.resolve();
  expect(write).not.toHaveBeenCalled();
  expect(handle.focus).not.toHaveBeenCalled();
  insert("git status");
  view.unmount();
  insert("git status");
  expect(handle.writeAtPrompt).toHaveBeenCalledOnce();
});

it("reports success only for a command inserted into the prompt", async () => {
  const { insert } = renderTerminal();
  handle.writeAtPrompt.mockResolvedValue(false);
  await expect(insert("git status")).resolves.toBe(false);
  handle.writeAtPrompt.mockResolvedValue(true);
  await expect(insert("git status")).resolves.toBe(true);
  expect(handle.writeAtPrompt).toHaveBeenLastCalledWith(
    "git status",
    expect.any(Function),
  );
  await expect(insert("git status\r")).resolves.toBe(false);
});

function renderPasteTab(tabPatch: Record<string, unknown> = {}) {
  const [focused, setFocused] = createSignal(true);
  const leaf = { kind: "leaf", id: 12, slotId: null, cwd: "/work" } as const;
  const tab = {
    kind: "terminal",
    id: 4,
    title: "Shell",
    activeLeafId: 12,
    tree: leaf,
    cwd: null,
    blocks: false,
    cold: false,
    private: false,
    customTitle: null,
    ...tabPatch,
  };
  const [space, setSpace] = createSignal<SpaceView_Serialize>({
    activeTabId: 4,
    tabMru: [4],
    tabs: [tab as unknown as Tab_Serialize],
  });
  let feature!: ReturnType<typeof createTerminalFeature>;
  const view = render(() => {
    feature = createTerminalFeature({
      space,
      spaceId: () => "work",
      environment: () => ({ kind: "local" }),
      close: vi.fn(),
      beginEditorNavigation: vi.fn(),
    });
    return (
      <feature.Terminal
        kind="terminal"
        tab={tab as never}
        leaf={leaf}
        visible
        focused={focused()}
        registerCapabilities={() => () => {}}
      />
    );
  });
  flush();
  return { view, feature, setSpace, setFocused };
}

it("pastes the coordinator start text into a focused terminal without sending it", async () => {
  const { feature } = renderPasteTab();
  await feature.insert(4, "use tyller agents");
  expect(commands.workspaceCommand).toHaveBeenCalledWith({
    kind: "focusTab",
    tabId: 4,
  });
  expect(paste).toHaveBeenCalledExactlyOnceWith(12, "use tyller agents");
});

it("sends nothing when bracketed paste is off", async () => {
  vi.useFakeTimers();
  const { toastEntries } = await import("@/ui/toast");
  ready.mockReturnValue(false);
  const { feature } = renderPasteTab();
  const pending = feature.insert(4, "line one\nline two");
  await vi.advanceTimersByTimeAsync(3100);
  await pending;
  expect(paste).not.toHaveBeenCalled();
  expect(toastEntries()[0]?.notification.title).toBe(
    "This terminal is not ready for text.",
  );
});

it("pastes nothing and says why for private, missing or split panes", async () => {
  const { toastEntries } = await import("@/ui/toast");
  const privateTab = renderPasteTab({ private: true });
  await privateTab.feature.insert(4, "hello");
  expect(paste).not.toHaveBeenCalled();
  expect(toastEntries()[0]?.notification.title).toBe("Tab is private");
  cleanup();

  const missing = renderPasteTab();
  await missing.feature.insert(99, "hello");
  expect(paste).not.toHaveBeenCalled();
  expect(toastEntries()[0]?.notification.title).toBe("Tab is gone");
  cleanup();

  const split = renderPasteTab({
    tree: {
      kind: "split",
      id: 40,
      dir: "row",
      ratios: [0.5, 0.5],
      children: [
        { kind: "leaf", id: 12, slotId: null, cwd: "/work" },
        { kind: "leaf", id: 13, slotId: null, cwd: "/work" },
      ],
    },
  });
  await split.feature.insert(4, "hello");
  expect(paste).not.toHaveBeenCalled();
  expect(toastEntries()[0]?.notification.title).toBe("Another pane is active");
});

it("activates a split tab's named pane before pasting into it", async () => {
  const tree = {
    kind: "split",
    id: 40,
    dir: "row",
    ratios: [0.5, 0.5],
    children: [
      { kind: "leaf", id: 12, slotId: null, cwd: "/work" },
      { kind: "leaf", id: 13, slotId: null, cwd: "/work" },
    ],
  };
  const { feature, setSpace } = renderPasteTab({
    tree,
    activeLeafId: 13,
  });
  vi.mocked(commands.workspacePane).mockImplementationOnce((async (
    _tabId: number,
    action: { kind: string; leafId?: number },
  ) => {
    if (action.kind === "focus" && action.leafId === 12) {
      setSpace((previous) => ({
        ...previous,
        tabs: previous.tabs.map(
          (item) => ({ ...item, activeLeafId: 12 }) as Tab_Serialize,
        ),
      }));
    }
    return null;
  }) as never);
  await feature.insert(4, "use tyller agents", 12);
  expect(commands.workspacePane).toHaveBeenCalledWith(4, {
    kind: "focus",
    leafId: 12,
  });
  expect(paste).toHaveBeenCalledExactlyOnceWith(12, "use tyller agents");
});
