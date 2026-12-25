import { commands, type Tab } from "@/core/commands";
import {
  activeTerminalCwd,
  WorkspaceInputBar,
} from "@/features/input-bar/WorkspaceInputBar";
import { cleanup, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@/core/commands", () => ({
  commands: {
    ptyShellName: vi.fn().mockResolvedValue("zsh"),
    ptySessionShell: vi.fn(),
  },
}));
vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => "macos" }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

it("keeps a block tab footer open and renders live OS, directory, branch and shell chips", async () => {
  const [branch, setBranch] = createSignal("main");
  const { getByText, getByTitle, container } = render(() => (
    <WorkspaceInputBar
      native
      block
      terminal
      cwd="/Users/dev/project"
      home="/Users/dev"
      branch={branch()}
    />
  ));
  // Without this state the style gives the bar no height.
  expect(
    container.querySelector('.tyller-reveal[data-state="open"][data-input-bar]'),
  ).toBeTruthy();
  expect(getByTitle("macOS").querySelector("svg")).toBeTruthy();
  expect(getByTitle("/Users/dev/project").textContent).toBe("~/project");
  expect(getByTitle("Branch: main")).toBeTruthy();
  await vi.waitFor(() => expect(getByText("zsh")).toBeTruthy());
  setBranch("feature/test");
  flush();
  expect(getByTitle("Branch: feature/test")).toBeTruthy();
  expect(commands.ptyShellName).toHaveBeenCalledOnce();
});

it("hides the footer when block is off and skips shell lookup", () => {
  const { container } = render(() => (
    <WorkspaceInputBar
      native
      block={false}
      terminal={false}
      cwd={null}
      home={null}
    />
  ));
  expect(container.querySelector("[data-input-bar]")).toBeNull();
  expect(commands.ptyShellName).not.toHaveBeenCalled();
});

it("resolves cwd from a focused nested leaf and falls back to tab cwd", () => {
  const terminal: Tab = {
    id: 1,
    title: "Terminal",
    kind: "terminal",
    cold: false,
    cwd: "/repo",
    activeLeafId: 2,
    blocks: true,
    private: false,
    tree: {
      kind: "split",
      id: 3,
      dir: "row",
      ratios: [0.5, 0.5],
      children: [
        { kind: "leaf", id: 4 },
        {
          kind: "split",
          id: 5,
          dir: "col",
          ratios: [0.5, 0.5],
          children: [
            { kind: "leaf", id: 2, cwd: "/repo/src" },
            { kind: "leaf", id: 6 },
          ],
        },
      ],
    },
  };
  expect(activeTerminalCwd(terminal)).toBe("/repo/src");
  expect(activeTerminalCwd({ ...terminal, activeLeafId: 6 })).toBe("/repo");
  expect(activeTerminalCwd(undefined)).toBeNull();
});

it("renders the block shell prompt focused with cwd", () => {
  const ui = render(() => (
    <WorkspaceInputBar
      native={false}
      block
      terminal
      leafId={2}
      prompt={(p) => (
        <input
          aria-label="Shell prompt"
          data-leaf={p.leafId}
          disabled={!p.focused}
        />
      )}
      cwd="/repo"
      home={null}
    />
  ));
  const prompt = ui.getByRole("textbox", {
    name: "Shell prompt",
  }) as HTMLInputElement;
  expect(prompt.disabled).toBe(false);
  expect(prompt.dataset.leaf).toBe("2");
});

it("tracks late terminal startup, replacement and the active pane", async () => {
  const [pty, setPty] = createSignal<number>();
  const [leaf, setLeaf] = createSignal(1);
  let finish!: (name: string) => void;
  vi.mocked(commands.ptySessionShell)
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    )
    .mockResolvedValueOnce("/usr/bin/fish")
    .mockResolvedValueOnce("C:\\Windows\\pwsh.exe");
  const view = render(() => (
    <WorkspaceInputBar
      native
      terminal
      block
      leafId={leaf()}
      ptyId={pty()}
      cwd={null}
      home={null}
    />
  ));
  flush();
  expect(commands.ptySessionShell).not.toHaveBeenCalled();
  expect(commands.ptyShellName).not.toHaveBeenCalled();
  setPty(88);
  flush();
  setPty(89);
  flush();
  await view.findByText("fish");
  finish("/bin/bash");
  await Promise.resolve();
  flush();
  expect(view.queryByText("bash")).toBeNull();
  expect(view.getByText("fish")).toBeDefined();
  setLeaf(2);
  setPty(90);
  flush();
  await view.findByText("pwsh");
  expect(vi.mocked(commands.ptySessionShell).mock.calls).toEqual([[88], [89], [90]]);
  setPty(undefined);
  flush();
  expect(view.queryByText("pwsh")).toBeNull();
});
