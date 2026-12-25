import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { TerminalPane } from "../TerminalPane";

const mocks = vi.hoisted(() => {
  const session = {
    backend: "ghostty-webgpu",
    retry: vi.fn(),
    error: vi.fn(),
    model: () => null,
    screenReader: () => false,
    focus: vi.fn(),
    writeAtPrompt: vi.fn(),
    getSelection: vi.fn(),
    scrollToBottom: vi.fn(() => true),
    writeShellKey: vi.fn(),
  };
  return {
    session,
    bind: vi.fn().mockReturnValue(session),
    blocks: {
      getMode: () => "prompt",
      focus: vi.fn(),
      model: {
        rows: 20,
        bufferLineAtViewportRow: (row: number) => row + 100,
        trackedSelection: vi.fn(),
      },
      controller: { selectAtLine: vi.fn() },
    },
  };
});

vi.mock("../createTerminalSession", () => ({
  createTerminalSession: mocks.bind,
}));
vi.mock("../TerminalBlockOverlay", () => ({
  default: () => null,
}));
vi.mock("@/features/terminal/ghostty/ghosttySession", () => ({
  ghosttyBlockGeometry: () => ({ top: 10, height: 20 }),
}));
vi.mock("@/features/terminal/ghostty/blockSessionRegistry", () => ({
  ghosttyBlocks: () => mocks.blocks,
}));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

it("keeps the same surface and handle through visibility changes and retries renderer errors", () => {
  const [visible, setVisible] = createSignal(true);
  const registerHandle = vi.fn();
  mocks.session.error.mockReturnValue({
    kind: "renderer",
    message: "GPU unavailable",
  });
  const view = render(() => (
    <TerminalPane
      tabId={11}
      leafId={17}
      visible={visible()}
      focused={visible()}
      dropTarget
      registerHandle={registerHandle}
    />
  ));
  flush();
  const sessionOptions = mocks.bind.mock.calls[0][0];
  const surface = sessionOptions.container();
  const pane = surface.parentElement;
  expect(sessionOptions.tabId).toBe(11);
  expect(registerHandle).toHaveBeenCalledWith(17, mocks.session);
  expect(pane.dataset.terminalDropLeaf).toBe("17");
  expect(screen.getByText("Drop file path here")).toBeDefined();
  expect(screen.getByRole("alert").textContent).toContain("GPU unavailable");
  fireEvent.click(screen.getByRole("button", { name: "Retry display" }));
  expect(mocks.session.retry).toHaveBeenCalledOnce();

  setVisible(false);
  flush();
  expect(sessionOptions.visible()).toBe(false);
  expect(sessionOptions.focused()).toBe(false);
  expect(sessionOptions.container()).toBe(surface);
  expect(pane.dataset.terminalDropLeaf).toBeUndefined();
  expect(screen.queryByText("Drop file path here")).toBeNull();
  view.unmount();
  expect(registerHandle).toHaveBeenLastCalledWith(17, null);
});

it("selects command blocks on plain clicks while leaving selection and modifier gestures alone", () => {
  mocks.session.error.mockReturnValue(null);
  render(() => <TerminalPane tabId={11} leafId={17} visible blocks />);
  flush();
  const surface = mocks.bind.mock.calls[0][0].container();
  const press = (options?: PointerEventInit) =>
    fireEvent.pointerDown(surface, {
      button: 0,
      clientY: 55,
      pointerId: 1,
      bubbles: true,
      ...options,
    });
  const release = (clientY: number) =>
    fireEvent.pointerUp(surface, {
      clientY,
      pointerId: 1,
      bubbles: true,
    });

  press();
  release(55);
  expect(mocks.blocks.controller.selectAtLine).toHaveBeenCalledWith(102);
  press({ metaKey: true });
  release(55);
  press();
  release(65);
  press();
  fireEvent.mouseDown(surface, { detail: 2 });
  release(55);
  mocks.blocks.model.trackedSelection.mockReturnValueOnce({});
  press();
  release(55);
  expect(mocks.blocks.controller.selectAtLine).toHaveBeenCalledOnce();
  expect(mocks.blocks.focus).toHaveBeenCalled();
});

const workerEnd = {
  tabId: 1,
  pane: 3,
  runId: "run-1",
  by: "coordinator" as const,
  reported: false,
  at: 0,
};

it("keeps the screen of a stopped worker with what happened under it", () => {
  mocks.session.error.mockReturnValue(null);
  const onOpenTask = vi.fn();
  const onClose = vi.fn();
  render(() => (
    <TerminalPane
      tabId={1}
      leafId={3}
      visible
      workerEnd={workerEnd}
      onOpenTask={onOpenTask}
      onClose={onClose}
    />
  ));
  flush();
  // Told early: nothing is said while the terminal still runs.
  expect(screen.queryByText(/stopped by/)).toBeNull();
  const options = mocks.bind.mock.calls[0][0];
  const surface = options.container();
  options.onExit(0);
  flush();
  expect(screen.getByText(/^Worker stopped by the coordinator at /)).toBeTruthy();
  expect(options.container()).toBe(surface);
  fireEvent.click(screen.getByRole("button", { name: "Open task" }));
  expect(onOpenTask).toHaveBeenCalledWith("run-1");
  fireEvent.click(screen.getByRole("button", { name: "Close tab" }));
  expect(onClose).toHaveBeenCalledOnce();
});

it("says that a lost terminal ended, and offers no retry that cannot work", () => {
  mocks.session.error.mockReturnValue({
    kind: "startup",
    message: "target is no longer live",
  });
  render(() => <TerminalPane tabId={1} leafId={3} visible onClose={vi.fn()} />);
  flush();
  expect(screen.getByText("This terminal ended")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.queryByRole("button", { name: "Open task" })).toBeNull();
  expect(screen.getByRole("button", { name: "Close tab" })).toBeTruthy();
});
