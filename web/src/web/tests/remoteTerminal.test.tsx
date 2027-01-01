// @vitest-environment jsdom
import { render } from "@solidjs/testing-library";
import { KeyAction, type KeyEvent } from "@tyller/ghostty-core/protocol";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";

const modelMock = vi.hoisted(() => {
  type Tracked = {
    anchor: { line: number; column: number };
    focus: { line: number; column: number };
    rectangular: boolean;
  } | null;
  const damage = () => () => undefined;
  let tracked: Tracked = null;
  let mouseTracking = false;
  const model = {
    setColors() {},
    viewportOriginLine: () => 0,
    readTextRange: () => "synthetic output",
    clearSearch: vi.fn(),
    setPixelSize: vi.fn(),
    cols: 80,
    rows: 24,
    deferPresentation: vi.fn(() => true),
    scrollPosition: () => ({ offset: 0, history: 0 }),
    modes: () => ({ mouseTracking }),
    trackedSelection: () => tracked,
    setSelection: (selection: Tracked) => {
      tracked = selection;
    },
    selectionText: vi.fn((selection: Tracked) =>
      selection ? "selected text" : "",
    ),
    bufferLineAtViewportRow: (row: number) => row,
    wordRangeAt: (point: { column: number }) => ({
      start: Math.max(0, point.column - 1),
      end: point.column + 3,
    }),
    lineEndColumn: () => 79,
    scrollBy: vi.fn(() => false),
    cursor: () => ({ x: 0, y: 0 }),
    consumeDamage: () => 0,
    subscribeDamage: damage,
    setReplySink: () => undefined,
    mode: () => false,
    kittyKeyboardFlags: () => 0,
    encodeKey: vi.fn(() => Uint8Array.of(3)),
    dispose: vi.fn(() => {
      tracked = null;
    }),
  };
  const reset = () => {
    tracked = null;
    mouseTracking = false;
    model.setPixelSize.mockClear();
    model.dispose.mockClear();
    model.dispose.mockImplementation(() => {
      tracked = null;
    });
    model.selectionText.mockClear();
    model.scrollBy.mockClear();
    model.encodeKey.mockClear();
  };
  return {
    model,
    reset,
    setTracked: (selection: Tracked) => {
      tracked = selection;
    },
    tracked: () => tracked,
    setMouseTracking: (value: boolean) => {
      mouseTracking = value;
    },
  };
});

const rendererMock = vi.hoisted(() => {
  const mocks = {
    render: vi.fn(),
    resize: vi.fn(),
    attach: vi.fn(),
    configure: vi.fn(),
    dispose: vi.fn(),
  };
  return {
    ...mocks,
    reset: () => {
      mocks.render.mockClear();
      mocks.resize.mockClear();
      mocks.attach.mockClear();
      mocks.configure.mockClear();
      mocks.dispose.mockClear();
    },
  };
});

vi.mock("../terminal/model", () => ({
  loadGhosttyCore: async () => ({}),
  rgbToInt: () => 0,
  measureTerminalFont: async () => ({
    deviceCellWidth: 8,
    deviceCellHeight: 16,
    scale: 1,
    cellWidth: 8,
    cellHeight: 16,
    capHeight: 11,
    baseline: 12,
  }),
  createRemoteModel: () => modelMock.model,
  fallbackTheme: () => ({
    palette: [],
    background: [0, 0, 0],
    foreground: [255, 255, 255],
    cursor: [255, 255, 255],
  }),
  gpuThemeFromRemote: (_theme: unknown, fallback: unknown) => fallback,
  WEB_TERMINAL_FONT: "monospace",
}));

vi.mock("../terminal/feed", () => ({
  RemoteTerminalFeed: class {
    theme = null;
    waiting = false;
    get cols() {
      return modelMock.model.cols;
    }
    get rows() {
      return modelMock.model.rows;
    }
    want() {}
    unwant() {}
    meta() {}
    snapshot() {}
    data() {}
    resize() {}
    exit() {}
  },
}));


vi.mock("@/features/terminal/ghostty/gpu/terminalVisuals", () => ({
  rgbToInt: () => 0,
  measureTerminalFont: async () => ({
    deviceCellWidth: 8,
    deviceCellHeight: 16,
    scale: 1,
    cellWidth: 8,
    cellHeight: 16,
    capHeight: 11,
    baseline: 12,
  }),
}));

vi.mock("@/features/terminal/ghostty/webgl/WebGlCellRenderer", () => ({
  WebGlCellRenderer: class {
    configure(...args: unknown[]) {
      rendererMock.configure(...args);
    }
    attach(...args: unknown[]) {
      rendererMock.attach(...args);
    }
    resize(...args: unknown[]) {
      rendererMock.resize(...args);
    }
    render(...args: unknown[]) {
      rendererMock.render(...args);
    }
    dispose() {
      rendererMock.dispose();
    }
  },
}));

vi.mock("@/features/terminal/ghostty/GhosttyBlocks", () => ({
  GhosttyBlocks: class {
    clear() {}
    dispose() {}
    handle() {}
  },
}));

vi.mock("@/features/terminal/ghostty/gpu/terminalFit", () => ({
  fitTerminalViewport: () => ({ cols: 100, rows: 40 }),
}));

vi.mock("@/features/terminal/ghostty/gpu/textContrast", () => ({
  NO_TEXT_CONTRAST: {},
}));

const apiMock = vi.hoisted(() => ({
  uploadTerminalImage: vi.fn(async () => ({path: "/tmp/a b.png", shell:"bash"})),
  sendResize: vi.fn(async () => undefined),
  sendInput: vi.fn(async () => undefined),
  documentQuery: () => "?document=n1",
}));
vi.mock("../api", () => apiMock);
const setColors = vi.hoisted(() => vi.fn(async () => null));
vi.mock("@/core/commands", async (original) => {
  const real = await original<typeof import("@/core/commands")>();
  return { ...real, commands: { ...real.commands, ptySetColors: setColors } };
});

import { toast } from "@/ui/toast";
import { Mods } from "@tyller/ghostty-core/protocol";
import { RemoteTerminal, RemoteTerminalView } from "../terminal/RemoteTerminal";
import { remoteTextReady } from "../terminal/remoteFileDrop";

class FakeEventSource {
  static instances: FakeEventSource[] = [];
  static CLOSED = 2;
  readyState = 1;
  url: string;
  listeners = new Map<string, Array<(e: unknown) => void>>();
  closed = false;
  constructor(url: string) {
    this.url = url;
    FakeEventSource.instances.push(this);
  }
  addEventListener(name: string, cb: (e: unknown) => void) {
    const list = this.listeners.get(name) ?? [];
    list.push(cb);
    this.listeners.set(name, list);
  }
  emit(name: string, data: unknown = "") {
    for (const cb of this.listeners.get(name) ?? []) cb({ data });
  }
  close() {
    this.closed = true;
    this.readyState = 2;
  }
}

afterEach(() => {
  modelMock.reset();
  modelMock.model.deferPresentation.mockReturnValue(true);
  Object.assign(modelMock.model, { cols: 80, rows: 24 });
  rendererMock.reset();
  FakeEventSource.instances = [];
  localStorage.removeItem("tyller.monitor.zoom");
  delete (document as unknown as { execCommand?: unknown }).execCommand;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const observers: Array<() => void> = [];
function stubDom() {
  observers.length = 0;
  vi.stubGlobal("EventSource", FakeEventSource as unknown);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(run: () => void) {
        observers.push(run);
      }
      observe() {}
      disconnect() {}
    },
  );
  vi.stubGlobal("requestAnimationFrame", () => 1);
  vi.stubGlobal("cancelAnimationFrame", () => undefined);
}

describe("RemoteTerminal stream lifecycle", () => {
  it("takes focus on activation without stealing it from another input", async () => {
    stubDom();
    const [focused, setFocused] = createSignal(false);
    const view = render(() => (
      <>
        <input aria-label="Other field" />
        <RemoteTerminal ptyId={9} app focused={focused()} />
      </>
    ));
    const terminal = await view.findByLabelText("Terminal input");
    setFocused(true);
    await vi.waitFor(() => expect(document.activeElement).toBe(terminal));
    setFocused(false);
    const field = view.getByLabelText("Other field");
    field.focus();
    await Promise.resolve();
    setFocused(true);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(document.activeElement).toBe(field);
    view.unmount();
  });

  it("tells the host the theme it draws with, only from the app page", async () => {
    stubDom();
    setColors.mockClear();
    const monitor = render(() => <RemoteTerminal ptyId={8} />);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    FakeEventSource.instances[0]!.emit("open");
    expect(setColors).not.toHaveBeenCalled();
    monitor.unmount();
    const app = render(() => <RemoteTerminal ptyId={9} app />);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(2));
    expect(modelMock.model.setPixelSize).toHaveBeenCalledWith(640, 384);
    FakeEventSource.instances[1]!.emit("open");
    expect(setColors).toHaveBeenCalledExactlyOnceWith(
      9,
      expect.objectContaining({ background: expect.any(Array) }),
    );
    app.unmount();
  });

  it("keeps the page palette local on a read-only app grant", async () => {
    stubDom();
    setColors.mockClear();
    const view = render(() => <RemoteTerminal ptyId={9} app canResize={false} />);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    FakeEventSource.instances[0]!.emit("open");
    expect(setColors).not.toHaveBeenCalled();
    view.unmount();
  });

  it("cancels pending resize when a tab disappears before the debounce", async () => {
    stubDom();
    apiMock.sendResize.mockClear();
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(800);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(640);
    const { unmount } = render(() => <RemoteTerminal ptyId={9} canResize />);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    unmount();
    await new Promise((resolve) => setTimeout(resolve, 200));
    expect(apiMock.sendResize).not.toHaveBeenCalled();
  });

  it("streams only visible leaves and never borrows a sibling PTY", async () => {
    stubDom();
    const [visible, show] = createSignal(false);
    const scopedTabs = {
      snapshot: () => ({
        version: 1,
        tabs: [{
          kind: "terminal", spaceId: "a", id: 5, title: "test", window: "main",
          panes: [
            { leafId: 11, ptyId: 101, active: true },
            { leafId: 12, ptyId: 102, active: false },
          ],
        }],
      }),
    };
    const pane = (leafId: number) => (
      <RemoteTerminalView
        tabId={5}
        leafId={leafId}
        visible={visible()}
        focused={false}
        spaceId={() => "a"}
        scopedTabs={scopedTabs}
        context={null}
        grant={{ input: false, tabs: false, app: true }}
      />
    );
    const { unmount } = render(() => <>{pane(12)}{pane(13)}</>);
    expect(FakeEventSource.instances).toHaveLength(0);
    show(true);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    const stream = FakeEventSource.instances[0]!;
    expect(stream.url).toContain("/api/pty/102/stream");
    show(false);
    await vi.waitFor(() => expect(stream.closed).toBe(true));
    unmount();
  });

  /** One `/app` pane per leaf; tab, leaf and PTY share a number (PTY + 100). */
  function panes(leaves: number[]) {
    const [shown, show] = createSignal(leaves[0]!);
    const [open, setOpen] = createSignal(leaves.map((id) => ({ id, pty: id + 100 })));
    const scopedTabs = {
      snapshot: () => ({
        version: 1,
        tabs: open().map(({ id, pty }) => ({
          kind: "terminal" as const, spaceId: "a", id, title: "test", window: "main",
          panes: [{ leafId: id, ptyId: pty, active: true }],
        })),
      }),
    };
    const view = render(() => (
      <>
        {leaves.map((id) => (
          <RemoteTerminalView
            tabId={id}
            leafId={id}
            visible={shown() === id}
            focused={shown() === id}
            spaceId={() => "a"}
            scopedTabs={scopedTabs}
            context={null}
            grant={{ input: true, tabs: false, app: true }}
          />
        ))}
      </>
    ));
    const terminal = (id: number) =>
      view.container.querySelector(`[data-terminal-drop-leaf="${id}"]`);
    const streams = (id: number) =>
      FakeEventSource.instances.filter((s) => s.url.includes(`/pty/${id + 100}/`));
    /** Shows `id` and waits until its stream is live. */
    const visit = async (id: number) => {
      const before = streams(id).length;
      show(id);
      await vi.waitFor(() => expect(streams(id).length).toBe(before + 1));
      streams(id).at(-1)!.emit("open");
    };
    return { view, terminal, streams, visit, setOpen, show };
  }
  it("exposes only the focused output when another terminal stays warm", async () => {
    stubDom();
    const { view, visit, show } = panes([1, 2]);
    await vi.waitFor(() => expect(view.getByRole("document").textContent).toBe("synthetic output"));
    await visit(2);
    await vi.waitFor(() => expect(view.getAllByRole("document")).toHaveLength(1));
    show(0);
    await vi.waitFor(() => expect(view.queryByRole("document")).toBeNull());
    view.unmount();
  });

  const openStreams = () => FakeEventSource.instances.filter((s) => !s.closed);

  it("keeps a hidden terminal and returns to it without a label", async () => {
    stubDom();
    apiMock.sendResize.mockClear();
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(800);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(640);
    modelMock.model.dispose.mockClear();
    const { view, terminal, streams, visit, show } = panes([21, 22]);
    await vi.waitFor(() => expect(streams(21)).toHaveLength(1));
    streams(21)[0]!.emit("open");
    const first = terminal(21);
    await visit(22);
    expect(streams(21)[0]!.closed).toBe(true);
    expect(openStreams()).toHaveLength(1);
    expect(terminal(21)).toBe(first);

    streams(22)[0]!.emit("control", "mine");
    streams(22)[0]!.emit("meta", "{}");
    // Waking the window must not resize the hidden shell.
    await new Promise((resolve) => setTimeout(resolve, 600));
    apiMock.sendResize.mockClear();
    window.dispatchEvent(new Event("focus"));
    await new Promise((resolve) => setTimeout(resolve, 200));
    expect((apiMock.sendResize.mock.calls as unknown[][]).map(([id]) => id)).toEqual([122]);

    show(21);
    await vi.waitFor(() => expect(streams(21)).toHaveLength(2));
    // Before the stream answers.
    expect(terminal(21)!.textContent).not.toContain("Opening terminal…");
    expect(terminal(21)).toBe(first);
    expect(openStreams()).toHaveLength(1);
    expect(modelMock.model.dispose).not.toHaveBeenCalled();
    view.unmount();
    expect(openStreams()).toHaveLength(0);
  });

  it("stays ready for text when its place on the page is worked out again", async () => {
    stubDom();
    const mode = vi.spyOn(modelMock.model, "mode").mockReturnValue(true as false);
    const [moved, move] = createSignal(0);
    const snapshot = {
      version: 1,
      tabs: [{
        kind: "terminal" as const, spaceId: "a", id: 31, title: "test", window: "main",
        panes: [{ leafId: 31, ptyId: 131, active: true }],
      }],
    };
    const view = render(() => (
      <RemoteTerminalView
        tabId={31}
        leafId={31}
        visible={moved() >= 0}
        focused
        spaceId={() => "a"}
        scopedTabs={{ snapshot: () => snapshot }}
        context={null}
        grant={{ input: true, tabs: false, app: true }}
      />
    ));
    await vi.waitFor(() => expect(remoteTextReady(31)).toBe(true));
    move(1);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(remoteTextReady(31)).toBe(true);
    view.unmount();
    expect(remoteTextReady(31)).toBe(false);
    mode.mockRestore();
  });

  it("names a slow opening only after half a second", async () => {
    stubDom();
    const { view, terminal, streams, show } = panes([21, 22]);
    const label = (id: number) =>
      terminal(id)!.querySelector('[role="status"]')!.textContent;
    await vi.waitFor(() => expect(streams(21)).toHaveLength(1));
    expect(label(21)).toBe("");
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(label(21)).toBe("");
    await vi.waitFor(() => expect(label(21)).toBe("Opening terminal…"));
    streams(21)[0]!.emit("open");
    await vi.waitFor(() => expect(label(21)).toBe(""));
    // Trouble is told at once.
    streams(21)[0]!.emit("error");
    await vi.waitFor(() => expect(label(21)).toBe("Reconnecting…"));
    show(22);
    await vi.waitFor(() => expect(streams(22)).toHaveLength(1));
    streams(22)[0]!.emit("open");
    await new Promise((resolve) => setTimeout(resolve, 600));
    expect(label(22)).toBe("");
    view.unmount();
  });

  it("a stream refused before hiding is opened anew on return", async () => {
    stubDom();
    const { view, terminal, streams, visit, show } = panes([21, 22]);
    await vi.waitFor(() => expect(streams(21)).toHaveLength(1));
    streams(21)[0]!.readyState = 2;
    streams(21)[0]!.emit("error");
    await vi.waitFor(() => expect(terminal(21)!.textContent).toContain("refused"));
    await visit(22);
    show(21);
    await vi.waitFor(() => expect(streams(21)).toHaveLength(2));
    view.unmount();
  });

  it("keeps the six terminals shown last and drops older ones", async () => {
    stubDom();
    const ids = [31, 32, 33, 34, 35, 36, 37, 38];
    const { view, terminal, streams, visit } = panes(ids);
    await vi.waitFor(() => expect(streams(31)).toHaveLength(1));
    for (const id of ids.slice(1, 7)) await visit(id);
    expect(terminal(31)).not.toBeNull();
    // Shown again, so 32 is now the oldest.
    await visit(31);
    await visit(38);
    await vi.waitFor(() => expect(terminal(32)).toBeNull());
    expect(ids.filter((id) => terminal(id))).toEqual([31, 33, 34, 35, 36, 37, 38]);
    expect(openStreams()).toHaveLength(1);
    await visit(32);
    expect(terminal(32)).not.toBeNull();
    view.unmount();
  });

  it("disposes a hidden terminal when its tab closes or its PTY changes", async () => {
    stubDom();
    const { view, terminal, streams, visit, setOpen } = panes([41, 42, 43]);
    await vi.waitFor(() => expect(streams(41)).toHaveLength(1));
    await visit(42);
    await visit(43);
    modelMock.model.dispose.mockClear();
    setOpen((tabs) => tabs.filter((tab) => tab.id !== 41));
    await vi.waitFor(() => expect(terminal(41)).toBeNull());
    expect(modelMock.model.dispose).toHaveBeenCalledTimes(1);
    setOpen((tabs) => tabs.map((tab) => (tab.id === 42 ? { ...tab, pty: 999 } : tab)));
    await vi.waitFor(() => expect(terminal(42)).toBeNull());
    expect(modelMock.model.dispose).toHaveBeenCalledTimes(2);
    expect(openStreams()).toHaveLength(1);
    view.unmount();
  });

  it("switching ptyId closes the old stream and opens the new one", async () => {
    stubDom();
    const [ptyId, setPtyId] = createSignal(1);
    const { unmount } = render(() => <RemoteTerminal ptyId={ptyId()} />);

    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    const first = FakeEventSource.instances[0]!;
    expect(first.url).toContain("/api/pty/1/stream");
    setPtyId(2);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(2));
    expect(first.closed).toBe(true);
    expect(FakeEventSource.instances[1]!.url).toContain("/api/pty/2/stream");
    unmount();
  });

  it("dispose cancels the pending reconnect (no delayed stream)", async () => {
    stubDom();
    const [ptyId] = createSignal(1);
    const { unmount } = render(() => <RemoteTerminal ptyId={ptyId()} />);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    const source = FakeEventSource.instances[0]!;
    // A dropped stream (not CLOSED) schedules a reconnect.
    source.emit("error");
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    unmount();
    await new Promise((resolve) => setTimeout(resolve, 1100));
    expect(FakeEventSource.instances).toHaveLength(1);
  });

  it("a dropped stream is closed before the next one opens", async () => {
    stubDom();
    const [ptyId] = createSignal(1);
    render(() => <RemoteTerminal ptyId={ptyId()} />);
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    const dropped = FakeEventSource.instances[0]!;
    dropped.readyState = 0;
    dropped.emit("error");
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(2), { timeout: 3000 });
    expect(FakeEventSource.instances.map((s) => s.closed)).toEqual([true, false]);
  });
});

describe("RemoteTerminal typing bar", () => {
  it("typingBar=false renders no TypingBar even when typing is true", async () => {
    stubDom();
    const { queryByRole, unmount } = render(() => (
      <RemoteTerminal ptyId={1} typing typingBar={false} />
    ));
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(1));
    expect(queryByRole("toolbar", { name: "Terminal keys" })).toBeNull();
    unmount();
  });

  it("typingBar overrides typing when true", async () => {
    stubDom();
    const { findByRole, unmount } = render(() => (
      <RemoteTerminal ptyId={1} typing={false} typingBar />
    ));
    expect(await findByRole("toolbar", { name: "Terminal keys" })).toBeTruthy();
    unmount();
  });
});

describe("terminals drawn ahead of their first visit", () => {
  type Tab = { id: number; pty: number | null; rank?: number; now?: boolean };
  const onPending = vi.fn();
  let visibility: DocumentVisibilityState = "visible";

  /** Views of one Space; `rank` as App.tsx gives it, PTY as the host does. */
  function space(initial: Tab[], limit?: number) {
    stubDom();
    vi.stubGlobal("requestAnimationFrame", (run: () => void) => setTimeout(run, 0));
    vi.stubGlobal("cancelAnimationFrame", (id: number) => clearTimeout(id));
    visibility = "visible";
    vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(800);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(640);
    modelMock.model.deferPresentation.mockReturnValue(false);
    Object.assign(modelMock.model, { cols: 100, rows: 40 });
    apiMock.sendResize.mockClear();
    apiMock.sendInput.mockClear();
    onPending.mockClear();
    const [shown, show] = createSignal(initial[0]!.id);
    const [tabs, setTabs] = createSignal(initial);
    const scopedTabs = {
      snapshot: () => ({
        version: 1,
        tabs: tabs().map(({ id, pty }) => ({
          kind: "terminal" as const, spaceId: "a", id, title: "test", window: "main",
          panes: [{ leafId: id, ptyId: pty, active: true }],
        })),
      }),
    };
    const view = render(() => (
      <>
        {initial.map(({ id }) => (
          <RemoteTerminalView
            tabId={id}
            leafId={id}
            visible={shown() === id}
            focused={shown() === id}
            spaceId={() => "a"}
            scopedTabs={scopedTabs}
            context={null}
            grant={{ input: true, tabs: false, app: true }}
            warmRank={tabs().find((tab) => tab.id === id)?.rank}
            warmLimit={limit}
            warmNow={tabs().find((tab) => tab.id === id)?.now}
            onPending={onPending}
          />
        ))}
      </>
    ));
    const all = () =>
      FakeEventSource.instances.map((s) => Number(/pty\/(\d+)/.exec(s.url)![1]));
    const open = () => FakeEventSource.instances.filter((s) => !s.closed);
    /** Waits for the stream of `pty` and lets the host answer it. */
    const answer = async (pty: number) => {
      const stream = await vi.waitFor(() => {
        const last = FakeEventSource.instances.at(-1);
        expect(last?.url).toContain(`/pty/${pty}/`);
        return last!;
      });
      for (const name of ["open", "meta", "snapshot"]) stream.emit(name, "{}");
      return stream;
    };
    return { view, show, setTabs, all, open, answer };
  }
  const tab = (id: number, rank?: number): Tab => ({ id, pty: id + 100, rank });
  const pause = (ms = 400) => new Promise((resolve) => setTimeout(resolve, ms));
  const setVisibility = (value: DocumentVisibilityState) => {
    visibility = value;
    document.dispatchEvent(new Event("visibilitychange"));
  };

  it("starts after the shown one, by rank, with one stream at a time", async () => {
    const { view, all, open, answer } = space([tab(1, 0), tab(2, 3), tab(3, 1), tab(4, 2)]);
    await vi.waitFor(() => expect(all()).toEqual([101]));
    await pause();
    // The shown terminal has no content yet.
    expect(all()).toEqual([101]);
    await answer(101);
    for (const pty of [103, 104, 102]) {
      const stream = await answer(pty);
      expect(open()).toHaveLength(2);
      await vi.waitFor(() => expect(stream.closed).toBe(true));
    }
    await pause();
    expect(all()).toEqual([101, 103, 104, 102]);
    expect(open()).toHaveLength(1);
    // The panes stay drawn, and none of them claimed its shell.
    expect(view.container.querySelectorAll("[data-terminal-drop-leaf]")).toHaveLength(4);
    expect((apiMock.sendResize.mock.calls as unknown[][]).every(([, , , , hidden]) => hidden)).toBe(true);
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    view.unmount();
  });

  it("never fits another page's terminal, even on wake, resize or hidden prefetch", async () => {
    const { view, answer } = space([tab(1, 0), tab(2, 1)]);
    const stream = await answer(101);
    expect(view.queryByLabelText("Zoom out")).toBeNull();
    stream.emit("control", "other");
    await answer(102);
    await view.findByText("Controlled on another device");
    expect(view.getByLabelText("Zoom out")).toBeTruthy();
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(700);
    observers.forEach((run) => run());
    window.dispatchEvent(new Event("focus"));
    await pause();
    expect(apiMock.sendResize).not.toHaveBeenCalled();
    stream.emit("control", "mine");
    await vi.waitFor(() => expect(view.queryByText("Controlled on another device")).toBeNull());
    expect(view.queryByLabelText("Zoom out")).toBeNull();
    stream.emit("control", "other");
    await view.findByText("Controlled on another device");
    view.unmount();
  });

  it("opens a visited pane without waiting for a hidden resize", async () => {
    const { view, show, all, open, answer } = space([tab(1, 0), tab(2, 1)]);
    await answer(101);
    await answer(102);
    show(2);
    await vi.waitFor(() => expect(all()).toContain(102));
    await pause();
    expect(apiMock.sendResize).not.toHaveBeenCalled();
    expect(open()).toHaveLength(1);
    view.unmount();
  });

  it("takes no focus and opens no pending terminal", async () => {
    const { view, all, answer } = space([tab(1, 0), { id: 2, pty: null, rank: 1 }, tab(3, 2), tab(4)]);
    await answer(101);
    const focused = document.activeElement;
    const stream = await answer(103);
    await vi.waitFor(() => expect(stream.closed).toBe(true));
    await pause();
    expect(document.activeElement).toBe(focused);
    expect(onPending).not.toHaveBeenCalled();
    // Without a rank (another Space) a terminal waits for its visit.
    expect(all()).toEqual([101, 103]);
    view.unmount();
  });

  it("stops at once on a switch and goes on with the visited pane's own stream", async () => {
    const { view, show, all, open, answer } = space([tab(1, 0), tab(2, 1), tab(3, 2)]);
    await answer(101);
    await vi.waitFor(() => expect(all()).toEqual([101, 102]));
    show(3);
    await vi.waitFor(() => expect(all()).toEqual([101, 102, 103]));
    expect(open().map((s) => s.url)).toEqual([expect.stringContaining("/pty/103/")]);
    // The unfinished one comes again once the new terminal is drawn.
    await answer(103);
    await vi.waitFor(() => expect(all()).toEqual([101, 102, 103, 102]));
    const warming = FakeEventSource.instances.at(-1)!;
    show(2);
    await vi.waitFor(() => expect(open()).toEqual([warming]));
    await pause();
    expect(open()).toEqual([warming]);
    expect(all()).toHaveLength(4);
    view.unmount();
  });

  it("opens a chosen pane at once, over the limit and before the one being drawn", async () => {
    const { view, show, setTabs, answer, all, open } = space([tab(1), tab(2, 0), tab(3, 1)], 1);
    await answer(101);
    await vi.waitFor(() => expect(all()).toEqual([101, 102]));
    setTabs([tab(1), tab(2, 0), { ...tab(3, 1), now: true }]);
    const chosen = await answer(103);
    await vi.waitFor(() => expect(open()).toHaveLength(1));
    // Drawn: the switch then needs no other answer before it shows.
    show(3);
    await vi.waitFor(() => expect(all().filter((pty) => pty === 103)).toHaveLength(2));
    expect(chosen.closed).toBe(true);
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    view.unmount();
  });

  it("does nothing in the background", async () => {
    const { view, all, open, answer } = space([tab(1, 0), tab(2, 1)]);
    await answer(101);
    await vi.waitFor(() => expect(all()).toEqual([101, 102]));
    setVisibility("hidden");
    await vi.waitFor(() => expect(open()).toHaveLength(0));
    await pause();
    expect(all()).toEqual([101, 102]);
    setVisibility("visible");
    await answer(101);
    await answer(102);
    view.unmount();
  });

  it("keeps to the limit and never drops a visited pane for one drawn ahead", async () => {
    const ids = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    const { view, show, all, answer } = space(ids.map((id) => tab(id, id)));
    const drawn = () =>
      [...view.container.querySelectorAll<HTMLElement>("[data-terminal-drop-leaf]")].map((el) => Number(el.dataset.terminalDropLeaf));
    await answer(101);
    for (const id of [2, 3, 4, 5, 6, 7]) await answer(id + 100);
    await pause();
    expect(all()).toHaveLength(7);
    // 1 was visited: the one drawn ahead last makes room.
    show(9);
    await answer(109);
    await vi.waitFor(() => expect(drawn()).toEqual([1, 2, 3, 4, 5, 6, 9]));
    await pause();
    expect(all()).toHaveLength(8);
    view.unmount();
  });

  it("draws fewer ahead with a lower limit, and again only for a new PTY", async () => {
    const tabs = [tab(1, 0), tab(2, 1), tab(3, 2), tab(4, 3)];
    const { view, setTabs, all, answer } = space(tabs, 2);
    await answer(101);
    await answer(102);
    await answer(103);
    await pause();
    expect(all()).toEqual([101, 102, 103]);
    setTabs(tabs.map((entry) => (entry.id === 2 ? { ...entry, pty: 202 } : { ...entry })));
    await answer(202);
    await pause();
    expect(all()).toEqual([101, 102, 103, 202]);
    view.unmount();
  });

  it("gives up on a host that refuses or does not answer", async () => {
    const { view, all, open, answer } = space([tab(1, 0), tab(2, 1), tab(3, 2)]);
    await answer(101);
    await vi.waitFor(() => expect(all()).toEqual([101, 102]));
    FakeEventSource.instances.at(-1)!.emit("error");
    await vi.waitFor(() => expect(all()).toEqual([101, 102, 103]));
    await vi.waitFor(() => expect(open()).toHaveLength(1), 6000);
    await pause(1200);
    expect(all()).toEqual([101, 102, 103]);
    view.unmount();
  }, 10_000);
});

describe("RemoteTerminal text selection", () => {
  type PointerInit = {
    clientX: number;
    clientY: number;
    pointerType?: string;
    pointerId?: number;
    detail?: number;
    buttons?: number;
    shiftKey?: boolean;
    altKey?: boolean;
  };

  function pointerOn(el: Element, type: string, init: PointerInit) {
    const event = new Event(type, { cancelable: true, bubbles: true });
    Object.assign(event, {
      pointerId: init.pointerId ?? 1,
      pointerType: init.pointerType ?? "mouse",
      button: 0,
      buttons: init.buttons ?? (type === "pointerup" ? 0 : 1),
      detail: init.detail ?? 1,
      clientX: init.clientX,
      clientY: init.clientY,
      shiftKey: init.shiftKey ?? false,
      altKey: init.altKey ?? false,
    });
    el.dispatchEvent(event);
    return event;
  }

  function drag(
    el: Element,
    from: [number, number],
    to: [number, number],
    options: { pointerType?: string; pointerId?: number } = {},
  ) {
    pointerOn(el, "pointerdown", {
      clientX: from[0],
      clientY: from[1],
      ...options,
    });
    pointerOn(el, "pointermove", {
      clientX: to[0],
      clientY: to[1],
      ...options,
    });
    pointerOn(el, "pointerup", {
      clientX: to[0],
      clientY: to[1],
      ...options,
    });
  }

  function touchEvent(
    el: Element,
    type: string,
    touches: Array<{ clientX: number; clientY: number }>,
  ) {
    const event = new Event(type, { cancelable: true, bubbles: true });
    Object.assign(event, {
      touches,
      changedTouches: touches,
      targetTouches: touches,
    });
    el.dispatchEvent(event);
    return event;
  }

  function setup(
    options: { zoom?: number; rect?: { width: number; height: number } } = {},
  ) {
    stubDom();
    vi.stubGlobal("requestAnimationFrame", (run: FrameRequestCallback) => {
      return setTimeout(() => run(0), 0) as unknown as number;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => clearTimeout(id));
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(800);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(640);
    const size = options.rect ?? { width: 640, height: 384 };
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      left: 0,
      top: 0,
      right: size.width,
      bottom: size.height,
      width: size.width,
      height: size.height,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    } as DOMRect);
    if (options.zoom !== undefined)
      localStorage.setItem("tyller.monitor.zoom", String(options.zoom));
    modelMock.model.deferPresentation.mockReturnValue(false);
    Object.assign(modelMock.model, { cols: 80, rows: 24 });
    apiMock.sendInput.mockClear();
    apiMock.sendResize.mockClear();
  }

  async function ready(view: ReturnType<typeof render>) {
    const input = await view.findByLabelText("Terminal input");
    await vi.waitFor(() => expect(rendererMock.attach).toHaveBeenCalled());
    return input as HTMLTextAreaElement;
  }

  function stubBrowser(userAgent = "Mozilla/5.0 (X11; Linux x86_64)") {
    vi.stubGlobal("navigator", { userAgent });
  }

  function stubCopyCommand(
    result = true,
    dispatch = true,
    userAgent = "Mozilla/5.0 (X11; Linux x86_64)",
  ) {
    const setData = vi.fn();
    const exec = vi.fn(() => {
      if (dispatch) {
        const event = new Event("copy", { cancelable: true });
        Object.assign(event, { clipboardData: { setData } });
        document.dispatchEvent(event);
      }
      return result;
    });
    Object.defineProperty(document, "execCommand", {
      configurable: true,
      value: exec,
    });
    stubBrowser(userAgent);
    return { setData, exec };
  }

  function makeScrollable(
    el: HTMLElement,
    scrollHeight = 1000,
    clientHeight = 200,
  ) {
    Object.defineProperty(el, "clientHeight", {
      configurable: true,
      value: clientHeight,
    });
    Object.defineProperty(el, "scrollHeight", {
      configurable: true,
      value: scrollHeight,
    });
    Object.defineProperty(el, "scrollTop", {
      configurable: true,
      writable: true,
      value: 0,
    });
  }

  function viewportOf(input: HTMLElement): HTMLElement {
    return input.parentElement!.parentElement!.parentElement!;
  }

  function lastRender(): { selection: unknown } | undefined {
    const calls = rendererMock.render.mock.calls;
    if (calls.length === 0) return undefined;
    return calls[calls.length - 1]![0] as { selection: unknown };
  }

  const selected = {
    anchor: { line: 0, column: 2 },
    focus: { line: 0, column: 6 },
    rectangular: false,
  };

  function press(input: HTMLElement, key: string, shiftKey = false) {
    const event = new KeyboardEvent("keydown", {
      key: shiftKey ? key.toUpperCase() : key,
      code: `Key${key.toUpperCase()}`,
      ctrlKey: true,
      shiftKey,
      bubbles: true,
      cancelable: true,
    });
    input.dispatchEvent(event);
    return event;
  }

  const sent = (call: number) =>
    new TextDecoder().decode(
      (apiMock.sendInput.mock.calls as unknown[][])[call]![1] as Uint8Array,
    );

  it("selects on a drag and gives the renderer its bounds", async () => {
    setup();
    const view = render(() => <RemoteTerminal ptyId={1} />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).toEqual(selected));
    await vi.waitFor(() => {
      const frame = lastRender();
      expect(frame?.selection).toEqual({
        startLine: 0,
        startColumn: 2,
        endLine: 0,
        endColumn: 6,
        left: 2,
        right: 6,
        rectangular: false,
      });
    });
    view.unmount();
  });

  it("scales the selection cells by fitScale", async () => {
    setup({ zoom: 0.5, rect: { width: 320, height: 192 } });
    const view = render(() => <RemoteTerminal ptyId={1} />);
    const input = await ready(view);
    drag(input, [8, 4], [24, 4]);
    await vi.waitFor(() => expect(modelMock.tracked()).toEqual(selected));
    view.unmount();
  });

  it("selects on a plain drag while the program tracks the mouse", async () => {
    setup();
    modelMock.setMouseTracking(true);
    const view = render(() => <RemoteTerminal ptyId={1} />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).toEqual(selected));
    view.unmount();
  });

  it("keeps focus in the terminal input after a selection press", async () => {
    setup();
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    expect(document.activeElement).not.toBe(input);
    pointerOn(input, "pointerdown", { clientX: 16, clientY: 8 });
    const down = new Event("mousedown", { cancelable: true, bubbles: true });
    Object.assign(down, { button: 0, detail: 1, clientX: 16, clientY: 8 });
    input.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(input);
    pointerOn(input, "pointermove", { clientX: 48, clientY: 8 });
    pointerOn(input, "pointerup", { clientX: 48, clientY: 8 });
    expect(document.activeElement).toBe(input);
    view.unmount();
  });

  it("copies by shortcut with the copy command fallback", async () => {
    setup();
    const { setData, exec } = stubCopyCommand();
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).not.toBeNull());

    const ctrlShiftC = new KeyboardEvent("keydown", {
      key: "C",
      code: "KeyC",
      ctrlKey: true,
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    input.dispatchEvent(ctrlShiftC);
    expect(ctrlShiftC.defaultPrevented).toBe(true);
    await vi.waitFor(() =>
      expect(setData).toHaveBeenCalledWith("text/plain", "selected text"),
    );
    expect(exec).toHaveBeenCalledWith("copy");

    setData.mockClear();
    exec.mockClear();
    const ctrlInsert = new KeyboardEvent("keydown", {
      key: "Insert",
      code: "Insert",
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    });
    input.dispatchEvent(ctrlInsert);
    expect(ctrlInsert.defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(setData).toHaveBeenCalledWith(
      "text/plain",
      "selected text",
    ));
    view.unmount();
  });

  it("copies by the Copy button and reports a failed copy", async () => {
    setup();
    const { setData } = stubCopyCommand();
    const view = render(() => <RemoteTerminal ptyId={1} typing typingBar app />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    const button = await view.findByLabelText("Copy selection");
    expect(button.className).toContain("hit-area");
    expect(viewportOf(input).contains(button)).toBe(false);
    button.click();
    await vi.waitFor(() => expect(setData).toHaveBeenCalledWith(
      "text/plain",
      "selected text",
    ));
    setData.mockClear();
    view.getByRole("button", { name: "Copy" }).click();
    await vi.waitFor(() => expect(setData).toHaveBeenCalledWith(
      "text/plain",
      "selected text",
    ));
    view.unmount();

    setup();
    stubCopyCommand(false, true);
    const failing = render(() => <RemoteTerminal ptyId={1} typing />);
    const failingInput = await ready(failing);
    drag(failingInput, [16, 8], [48, 8]);
    const error = vi.spyOn(toast, "error");
    (await failing.findByLabelText("Copy selection")).click();
    await vi.waitFor(() =>
      expect(error).toHaveBeenCalledWith("Could not copy to the clipboard"),
    );
    failing.unmount();
  });

  it("copies with Cmd+C on a Mac and leaves Ctrl+C as interrupt", async () => {
    setup();
    const { setData } = stubCopyCommand(
      true,
      true,
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
    );
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).not.toBeNull());
    const cmdC = new KeyboardEvent("keydown", {
      key: "c",
      code: "KeyC",
      metaKey: true,
      bubbles: true,
      cancelable: true,
    });
    input.dispatchEvent(cmdC);
    expect(cmdC.defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(setData).toHaveBeenCalledWith(
      "text/plain",
      "selected text",
    ));
    expect(modelMock.tracked()).not.toBeNull();
    setData.mockClear();
    press(input, "c");
    await vi.waitFor(() => expect(apiMock.sendInput).toHaveBeenCalledTimes(1));
    expect(sent(0)).toBe("\x03");
    expect(setData).not.toHaveBeenCalled();
    view.unmount();
  });

  it("copies with plain Ctrl+C, clears the selection and interrupts next", async () => {
    setup();
    const { setData } = stubCopyCommand();
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).not.toBeNull());
    expect(press(input, "c").defaultPrevented).toBe(true);
    expect(setData).toHaveBeenCalledExactlyOnceWith(
      "text/plain",
      "selected text",
    );
    await vi.waitFor(() => expect(modelMock.tracked()).toBeNull());
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    press(input, "c");
    await vi.waitFor(() => expect(apiMock.sendInput).toHaveBeenCalledTimes(1));
    expect(sent(0)).toBe("\x03");
    view.unmount();
  });

  it("keeps the selection when the copy fails", async () => {
    setup();
    stubCopyCommand(false);
    const error = vi.spyOn(toast, "error");
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).not.toBeNull());
    press(input, "c");
    await vi.waitFor(() =>
      expect(error).toHaveBeenCalledWith("Could not copy to the clipboard"),
    );
    expect(modelMock.tracked()).not.toBeNull();
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    view.unmount();
  });

  it("interrupts over a selection when smart copy is off", async () => {
    setup();
    const { setData } = stubCopyCommand();
    const view = render(() => (
      <RemoteTerminal ptyId={1} typing smartCopyPaste={false} />
    ));
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).not.toBeNull());
    press(input, "c");
    await vi.waitFor(() => expect(apiMock.sendInput).toHaveBeenCalledTimes(1));
    expect(setData).not.toHaveBeenCalled();
    view.unmount();
  });

  it.each(["live", "changed", "invalid"] as const)("routes one device image to its original pane (%s)", async (scenario) => {
    setup();
    stubBrowser();
    const [active, focus] = createSignal(true);
    const view = render(() => <RemoteTerminal ptyId={7} app typing focused={active()} session="s" documentNonce="d" />);
    const input = await ready(view);
    const image = new File(["bytes"], "test", {type: scenario === "invalid" ? "image/svg+xml" : "image/png"});
    const event = new Event("paste", { bubbles:true, cancelable:true });
    Object.assign(event, {clipboardData: {getData: () => "", files:[image]}});
    const upload = apiMock.uploadTerminalImage.mockClear();
    let finish = () => {};
    if (scenario !== "invalid") upload.mockImplementationOnce(() => new Promise(resolve => {
      finish = () => resolve({path:"/tmp/a b.png", shell:"bash"});
    }));
    press(input, "v");
    input.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    if (scenario !== "invalid") {
      await vi.waitFor(() => expect(upload).toHaveBeenCalledExactlyOnceWith(7, image, "d", "s"));
      if (scenario === "changed") focus(false);
      finish();
    } else expect(upload).not.toHaveBeenCalled();
    await new Promise(resolve => setTimeout(resolve, 10));
    if (scenario === "live") {
      expect(apiMock.sendInput).toHaveBeenCalledExactlyOnceWith(7, new TextEncoder().encode("'/tmp/a b.png' "), "d", "s");
    } else expect(apiMock.sendInput).not.toHaveBeenCalled();
    view.unmount();
  });

  it.each(["ordered", "interrupt", "search", "failed"])(
    "orders input from the image gesture through Enter (%s)", async scenario => {
      setup();
      stubBrowser();
      const view = render(() => <RemoteTerminal ptyId={7} app typing focused session="s" documentNonce="d" />);
      const input = await ready(view);
      input.focus();
      let finish = () => {};
      const upload = apiMock.uploadTerminalImage.mockClear();
      upload.mockImplementationOnce(() => new Promise((resolve, reject) => {
        finish = () => scenario === "failed" ? reject(Error("upload")) :
          resolve({path:"/tmp/a b.png", shell:"bash"});
      }));
      const paste = (text: string, type = "image/png") => {
        const file = new File(["bytes"], "test", {type});
        input.dispatchEvent(Object.assign(new Event("paste", {bubbles:true, cancelable:true}),
          {clipboardData: {getData: () => text, files:[file]}}));
      };
      paste("");
      await vi.waitFor(() => expect(upload).toHaveBeenCalledOnce());
      paste("after-image");
      paste("mixed-text", "image/svg+xml");
      modelMock.model.encodeKey.mockReturnValueOnce(Uint8Array.of(13));
      input.dispatchEvent(new KeyboardEvent("keydown", {key:"Enter", code:"Enter", bubbles:true}));
      expect(apiMock.sendInput).not.toHaveBeenCalled();
      if (scenario === "interrupt") press(input, "c");
      if (scenario === "search") {
        const search = document.body.appendChild(document.createElement("input"));
        search.focus();
        input.focus();
        search.remove();
      }
      finish();
      await new Promise(resolve => setTimeout(resolve, 10));
      expect(upload).toHaveBeenCalledOnce();
      const actual = apiMock.sendInput.mock.calls.map((_, i) => sent(i));
      if (scenario === "ordered") expect(actual).toEqual(["'/tmp/a b.png' ", "after-image", "mixed-text", "\r"]);
      else expect(actual).toEqual(scenario === "interrupt" ? ["\x03"] : []);
      view.unmount();
    });

  it("sends Kitty repeats and releases once, releases on blur and reports DEC focus", async () => {
    setup();
    stubBrowser();
    const model = modelMock.model;
    vi.spyOn(model,"kittyKeyboardFlags").mockReturnValue(3);
    vi.spyOn(model,"modes").mockReturnValue({mouseTracking:false, focusReporting:true} as never);
    model.encodeKey.mockImplementation(((event:KeyEvent) => {
      const type = new Map([[KeyAction.PRESS,""],[KeyAction.REPEAT,":2"],[KeyAction.RELEASE,":3"]]);
      return new TextEncoder().encode("\x1b[97;5"+type.get(event.action)+"u");
    }) as never);
    const view = render(() => <RemoteTerminal ptyId={7} app typing focused session="s" documentNonce="d" />);
    const input = await ready(view);
    input.blur();
    apiMock.sendInput.mockClear();
    input.focus();
    const fire = (type:string, repeat=false) => input.dispatchEvent(new KeyboardEvent(type,
      {key:"a",code:"KeyA",ctrlKey:true,bubbles:true,cancelable:true,repeat}));
    fire("keydown");
    fire("keydown",true);
    fire("keyup");
    fire("keyup");
    fire("keydown");
    input.blur();
    fire("keyup");
    expect(apiMock.sendInput.mock.calls.map((_,i) => sent(i))).toEqual([
      "\x1b[I", "\x1b[97;5u", "\x1b[97;5:2u", "\x1b[97;5:3u", "\x1b[97;5u", "\x1b[97;5:3u", "\x1b[O",
    ]);
    model.encodeKey.mockImplementation(() => Uint8Array.of(3));
    view.unmount();
  });

  it("sends the Ctrl+V key when the clipboard has no text", async () => {
    setup();
    stubBrowser();
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    const paste = () => {
      const event = new Event("paste", { bubbles: true, cancelable: true });
      Object.assign(event, { clipboardData: { getData: () => "" } });
      input.dispatchEvent(event);
      return event;
    };
    // From the browser's menu there is no key to pass on.
    expect(paste().defaultPrevented).toBe(false);
    press(input, "v", true);
    paste();
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    expect(press(input, "v").defaultPrevented).toBe(false);
    expect(paste().defaultPrevented).toBe(true);
    expect(modelMock.model.encodeKey).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ utf8: "v", mods: Mods.CTRL }),
    );
    expect(apiMock.sendInput).toHaveBeenCalledOnce();
    view.unmount();
  });

  it("prevents Ctrl+Shift+C without a selection", async () => {
    setup();
    const { setData, exec } = stubCopyCommand();
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    const key = new KeyboardEvent("keydown", {
      key: "C",
      code: "KeyC",
      ctrlKey: true,
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    input.dispatchEvent(key);
    expect(key.defaultPrevented).toBe(true);
    await Promise.resolve();
    expect(setData).not.toHaveBeenCalled();
    expect(exec).not.toHaveBeenCalled();
    view.unmount();
  });

  it("lets paste chords through and pastes the browser text", async () => {
    setup();
    stubBrowser();
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    const chords: Array<KeyboardEventInit> = [
      { key: "v", code: "KeyV", ctrlKey: true },
      { key: "V", code: "KeyV", ctrlKey: true, shiftKey: true },
      { key: "Insert", code: "Insert", shiftKey: true },
    ];
    for (const init of chords) {
      const key = new KeyboardEvent("keydown", {
        ...init,
        bubbles: true,
        cancelable: true,
      });
      input.dispatchEvent(key);
      expect(key.defaultPrevented).toBe(false);
    }
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.assign(paste, {
      clipboardData: { getData: () => "pasted" },
    });
    input.dispatchEvent(paste);
    expect(paste.defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(apiMock.sendInput).toHaveBeenCalledTimes(1));
    const pasteCall = (apiMock.sendInput.mock.calls as unknown[][])[0]!;
    const bytes = pasteCall[1] as Uint8Array;
    expect(new TextDecoder().decode(bytes)).toBe("pasted");
    view.unmount();
  });

  it("tells the Paste key when the clipboard cannot be read", async () => {
    setup();
    stubBrowser();
    const info = vi.spyOn(toast, "info");
    const view = render(() => <RemoteTerminal ptyId={1} app typing typingBar />);
    await ready(view);
    view.getByTitle("Paste (Ctrl+V)").click();
    await vi.waitFor(() =>
      expect(info).toHaveBeenCalledWith(
        "Use the keyboard or a long press to paste",
      ),
    );
    expect(info).not.toHaveBeenCalledWith("Nothing to paste");
    view.unmount();
  });

  it("clears the selection on a click without a drag", async () => {
    setup();
    const view = render(() => <RemoteTerminal ptyId={1} />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).toEqual(selected));
    pointerOn(input, "pointerdown", { clientX: 32, clientY: 8 });
    pointerOn(input, "pointerup", { clientX: 32, clientY: 8 });
    expect(modelMock.tracked()).toBeNull();
    await vi.waitFor(() => expect(view.queryByLabelText("Copy selection")).toBeNull());
    await vi.waitFor(() => {
      const frame = lastRender();
      expect(frame?.selection).toBeNull();
    });
    view.unmount();
  });

  it("keeps scrolling on a swipe and selects nothing", async () => {
    setup();
    const view = render(() => <RemoteTerminal ptyId={1} />);
    const input = await ready(view);
    const viewport = viewportOf(input);
    makeScrollable(viewport);
    pointerOn(input, "pointerdown", {
      pointerType: "touch",
      pointerId: 5,
      clientX: 100,
      clientY: 300,
    });
    expect(modelMock.tracked()).toBeNull();
    touchEvent(input, "touchstart", [{ clientX: 100, clientY: 300 }]);
    pointerOn(input, "pointermove", {
      pointerType: "touch",
      pointerId: 5,
      clientX: 100,
      clientY: 200,
    });
    touchEvent(input, "touchmove", [{ clientX: 100, clientY: 200 }]);
    pointerOn(input, "pointerup", {
      pointerType: "touch",
      pointerId: 5,
      clientX: 100,
      clientY: 200,
    });
    touchEvent(input, "touchend", []);
    expect(viewport.scrollTop).toBe(100);
    expect(modelMock.tracked()).toBeNull();
    await new Promise((resolve) => setTimeout(resolve, 550));
    expect(modelMock.tracked()).toBeNull();
    const frame = lastRender();
    expect(frame?.selection).toBeNull();
    view.unmount();
  });

  function program(modes: number[], alternateScreen = false) {
    const { model } = modelMock;
    vi.spyOn(model, "modes").mockReturnValue({
      mouseTracking: modes.some((mode) => [9, 1000, 1002, 1003].includes(mode)),
      alternateScreen,
    } as never);
    vi.spyOn(model, "mode").mockImplementation(((mode: number) =>
      modes.includes(mode)) as never);
  }
  const wheel = (el: HTMLElement, init: WheelEventInit) =>
    el.dispatchEvent(
      new WheelEvent("wheel", {
        clientX: 20,
        clientY: 40,
        bubbles: true,
        cancelable: true,
        ...init,
      }),
    );
  const swipe = (el: HTMLElement, from: number, to: number) => {
    touchEvent(el, "touchstart", [{ clientX: 20, clientY: from }]);
    touchEvent(el, "touchmove", [{ clientX: 20, clientY: to }]);
    touchEvent(el, "touchend", []);
  };

  it("routes a tracked drag to the program and preserves Shift selection", async () => {
    setup();
    program([1002, 1016]);
    const view = render(() => <RemoteTerminal ptyId={7} app typing focused session="s" documentNonce="d" />);
    const input = await ready(view);
    drag(input,[16,8],[18,9]);
    expect(apiMock.sendInput.mock.calls.map((_,i) => sent(i))).toEqual([
      "\x1b[<0;17;9M", "\x1b[<32;19;10M", "\x1b[<0;19;10m",
    ]);
    expect(modelMock.tracked()).toBeNull();
    pointerOn(input,"pointerdown",{clientX:16,clientY:8,shiftKey:true});
    pointerOn(input,"pointermove",{clientX:48,clientY:8,shiftKey:true});
    pointerOn(input,"pointerup",{clientX:48,clientY:8,shiftKey:true});
    expect(apiMock.sendInput).toHaveBeenCalledTimes(3);
    await vi.waitFor(() => expect(modelMock.tracked()).not.toBeNull());
    view.unmount();
  });

  it.each([9, 1000, 1002, 1003])(
    "reports one touch tap in DEC mode %i",
    async (mode) => {
      setup({ zoom: 0.5, rect: { width: 320, height: 192 } });
      program([mode, 1006]);
      const view = render(() => <RemoteTerminal ptyId={1} typing app />);
      const input = await ready(view);
      const point = { pointerType: "touch", clientX: 10, clientY: 20 };
      pointerOn(input, "pointerdown", point);
      expect(apiMock.sendInput).not.toHaveBeenCalled();
      pointerOn(input, "pointerup", point);
      expect(apiMock.sendInput).toHaveBeenCalledTimes(1);
      expect(sent(0)).toBe("\x1b[<0;3;3M" + (mode === 9 ? "" : "\x1b[<0;3;3m"));
      view.unmount();
    },
  );

  it("keeps a tracked tap local in a read-only pane", async () => {
    setup();
    program([1000, 1006]);
    const view = render(() => <RemoteTerminal ptyId={1} />);
    const input = await ready(view);
    const point = { pointerType: "touch", clientX: 20, clientY: 40 };
    pointerOn(input, "pointerdown", point);
    pointerOn(input, "pointerup", point);
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    view.unmount();
  });

  it("reports only completed taps while mouse tracking is on", async () => {
    setup();
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    const point = { pointerType: "touch", clientX: 20, clientY: 40 };
    pointerOn(input, "pointerdown", point);
    pointerOn(input, "pointerup", point);
    program([1000]);
    drag(input, [20, 40], [20, 80], { pointerType: "touch" });
    pointerOn(input, "pointerdown", point);
    pointerOn(input, "pointercancel", point);
    pointerOn(input, "pointerup", point);
    pointerOn(input, "pointerdown", point);
    pointerOn(input, "pointerdown", { ...point, pointerId: 2 });
    pointerOn(input, "pointerup", point);
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    pointerOn(input, "pointerdown", point);
    pointerOn(input, "pointerup", point);
    expect(sent(0)).toBe("\x1b[M ##\x1b[M###");
    view.unmount();
  });

  it.each([
    ["wheel reports", [1002, 1006], true, "\x1b[<64;3;3M", "\x1b[<65;3;3M"],
    ["legacy wheel reports", [1002], true, "\x1b[M`##", "\x1b[Ma##"],
    ["cursor keys", [1007], true, "\x1b[A".repeat(3), "\x1b[B".repeat(3)],
    [
      "application cursor keys",
      [1, 1007],
      true,
      "\x1bOA".repeat(3),
      "\x1bOB".repeat(3),
    ],
  ] as const)(
    "sends %s for the wheel and a swipe",
    async (_name, modes, alternate, up, down) => {
      setup();
      program([...modes], alternate);
      const view = render(() => <RemoteTerminal ptyId={1} typing />);
      const input = await ready(view);
      wheel(input, { deltaY: -48 });
      wheel(input, { deltaY: 48 });
      swipe(input, -8, 40);
      swipe(input, 88, 40);
      expect([0, 1, 2, 3].map(sent)).toEqual([up, down, up, down]);
      expect(modelMock.model.scrollBy).not.toHaveBeenCalled();
      view.unmount();
    },
  );

  it("limits the reports of one event and leaves page zoom alone", async () => {
    setup();
    program([1002, 1006], true);
    const view = render(() => <RemoteTerminal ptyId={1} typing />);
    const input = await ready(view);
    wheel(input, { deltaY: -200, ctrlKey: true });
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    wheel(input, { deltaY: -100_000 });
    expect(apiMock.sendInput).toHaveBeenCalledOnce();
    expect(sent(0)).toBe("\x1b[<64;3;3M".repeat(10));
    view.unmount();
  });

  it("moves the scrollback for Shift, the normal screen and a page that may not type", async () => {
    const scrolls = async (
      typing: boolean,
      modes: number[],
      init: WheelEventInit,
    ) => {
      setup();
      modelMock.model.scrollBy.mockClear();
      program(modes);
      const view = render(() => <RemoteTerminal ptyId={1} typing={typing} />);
      wheel(await ready(view), init);
      expect(modelMock.model.scrollBy).toHaveBeenCalledExactlyOnceWith(-3);
      expect(apiMock.sendInput).not.toHaveBeenCalled();
      view.unmount();
    };
    await scrolls(true, [1007], { deltaY: -48 });
    await scrolls(true, [1002], { deltaX: -48, shiftKey: true });
    await scrolls(false, [1002, 1006], { deltaY: -48 });
  });

  it("offers a report like a paste, so a refused one stops no typing", async () => {
    setup();
    program([1002, 1006], true);
    const allowInput = vi.fn(() => false);
    const view = render(() => (
      <RemoteTerminal ptyId={1} typing allowInput={allowInput} />
    ));
    wheel(await ready(view), { deltaY: -48 });
    expect(allowInput).toHaveBeenCalledExactlyOnceWith(
      expect.any(Uint8Array),
      true,
    );
    expect(apiMock.sendInput).not.toHaveBeenCalled();
    view.unmount();
  });

  it("selects a word on a long press, extends on move and clears on tap", async () => {
    setup();
    const view = render(() => <RemoteTerminal ptyId={1} />);
    const input = await ready(view);
    const viewport = viewportOf(input);
    makeScrollable(viewport);
    const start = {
      pointerType: "touch",
      pointerId: 7,
      clientX: 16,
      clientY: 8,
    };
    pointerOn(input, "pointerdown", start);
    touchEvent(input, "touchstart", [{ clientX: 16, clientY: 8 }]);
    expect(modelMock.tracked()).toBeNull();
    await new Promise((resolve) => setTimeout(resolve, 550));
    await vi.waitFor(() =>
      expect(modelMock.tracked()).toEqual({
        anchor: { line: 0, column: 1 },
        focus: { line: 0, column: 5 },
        rectangular: false,
      }),
    );
    const copyButton = await view.findByLabelText("Copy selection");
    pointerOn(input, "pointermove", {
      ...start,
      clientX: 48,
      clientY: 8,
    });
    const move = touchEvent(input, "touchmove", [{ clientX: 48, clientY: 8 }]);
    expect(move.defaultPrevented).toBe(true);
    expect(modelMock.tracked()).toEqual({
      anchor: { line: 0, column: 1 },
      focus: { line: 0, column: 9 },
      rectangular: false,
    });
    expect(viewport.scrollTop).toBe(0);
    const menu = new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
    });
    input.dispatchEvent(menu);
    expect(menu.defaultPrevented).toBe(true);
    pointerOn(input, "pointerup", {
      ...start,
      clientX: 48,
      clientY: 8,
    });
    touchEvent(input, "touchend", []);
    expect(modelMock.tracked()).not.toBeNull();
    expect(view.queryByLabelText("Copy selection")).toBe(copyButton);

    pointerOn(input, "pointerdown", start);
    touchEvent(input, "touchstart", [{ clientX: 16, clientY: 8 }]);
    pointerOn(input, "pointerup", start);
    touchEvent(input, "touchend", []);
    expect(modelMock.tracked()).toBeNull();
    await vi.waitFor(() => expect(view.queryByLabelText("Copy selection")).toBeNull());
    view.unmount();
  });

  it("has no selection in a new model", async () => {
    setup();
    const [pty, setPty] = createSignal(1);
    const view = render(() => <RemoteTerminal ptyId={pty()} />);
    const input = await ready(view);
    drag(input, [16, 8], [48, 8]);
    await vi.waitFor(() => expect(modelMock.tracked()).toEqual(selected));
    expect(view.queryByLabelText("Copy selection")).not.toBeNull();
    setPty(2);
    await vi.waitFor(() => expect(rendererMock.attach).toHaveBeenCalledTimes(2));
    await vi.waitFor(() => expect(modelMock.tracked()).toBeNull());
    await vi.waitFor(() => expect(view.queryByLabelText("Copy selection")).toBeNull());
    view.unmount();
  });
});

describe("a pane without a live terminal", () => {
  type Pane = { ptyId: number | null; ended?: boolean };
  const end = {
    tabId: 1, pane: 1, runId: "run-1", by: "coordinator" as const, reported: false, at: 0,
  };
  function pane(initial: Pane, told?: typeof end) {
    stubDom();
    const [state, setState] = createSignal(initial);
    const [workerEnd, setWorkerEnd] = createSignal(told);
    const onOpenTask = vi.fn();
    const onClose = vi.fn();
    const view = render(() => (
      <RemoteTerminalView
        tabId={1}
        leafId={1}
        visible
        focused
        spaceId={() => "a"}
        scopedTabs={{
          snapshot: () => ({
            version: 1,
            tabs: [{
              kind: "terminal" as const, spaceId: "a", id: 1, title: "t", window: "main",
              panes: [{ leafId: 1, active: true, ...state() }],
            }],
          }),
        }}
        context={null}
        grant={{ input: true, tabs: true, app: true }}
        typingBar
        workerEnd={workerEnd()}
        onOpenTask={onOpenTask}
        onClose={onClose}
      />
    ));
    return { view, setState, setWorkerEnd, onOpenTask, onClose };
  }

  it("says Connecting... while the terminal is still to come", async () => {
    const { view } = pane({ ptyId: null });
    expect(await view.findByText("Connecting...")).toBeTruthy();
    expect(view.container.textContent).not.toMatch(/disconnected|ended/);
    view.unmount();
  });

  it("says that a lost terminal ended, with Close tab only", async () => {
    const { view, onClose } = pane({ ptyId: null, ended: true });
    expect(await view.findByText("This terminal ended")).toBeTruthy();
    expect(view.queryByRole("button", { name: "Open task" })).toBeNull();
    view.getByRole("button", { name: "Close tab" }).click();
    expect(onClose).toHaveBeenCalledOnce();
    view.unmount();
  });

  it("keeps a stopped worker's last screen with the reason under it", async () => {
    const { view, setState, setWorkerEnd, onOpenTask } = pane({ ptyId: 7 });
    const screen = await vi.waitFor(() => {
      const found = view.container.querySelector("[data-terminal-drop-leaf]");
      expect(found).toBeTruthy();
      return found;
    });
    expect(view.getByRole("toolbar", { name: "Terminal keys" })).toBeTruthy();
    setState({ ptyId: null, ended: true });
    setWorkerEnd(end);
    expect(await view.findByText(/^Worker stopped by the coordinator at /)).toBeTruthy();
    expect(view.container.querySelector("[data-terminal-drop-leaf]")).toBe(screen);
    expect(view.queryByRole("toolbar", { name: "Terminal keys" })).toBeNull();
    view.getByRole("button", { name: "Open task" }).click();
    expect(onOpenTask).toHaveBeenCalledWith("run-1");
    view.unmount();
  });

  it("says it as soon as the shown process exits, before the host drops it", async () => {
    const { view } = pane({ ptyId: 7 }, end);
    const stream = await vi.waitFor(() => {
      const last = FakeEventSource.instances.at(-1);
      expect(last?.url).toContain("/pty/7/");
      return last!;
    });
    expect(view.queryByText(/Worker stopped/)).toBeNull();
    stream.emit("exit", '{"code":0}');
    expect(await view.findByText(/^Worker stopped by the coordinator at /)).toBeTruthy();
    expect(view.queryByText("This terminal has exited.")).toBeNull();
    view.unmount();
  });
});
