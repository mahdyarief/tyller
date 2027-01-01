import { readFile } from "node:fs/promises";
import {
  disposeGhosttyBlocks,
  ghosttyBlocks,
} from "@/features/terminal/ghostty/blockSessionRegistry";
import { createTerminalActivity } from "@/features/terminal/remote";
import { ghosttyWasmPath } from "@/features/terminal/tests/ghosttyWasmPath";
import { toast } from "@/ui/toast";
import { render } from "@solidjs/testing-library";
import { TyllerGhostty } from "@tyller/ghostty-core/adapted";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";

const core = vi.hoisted(() => ({ value: null as unknown }));
vi.mock("../terminal/model", async (original) => ({
  ...(await original<typeof import("../terminal/model")>()),
  loadGhosttyCore: async () => core.value,
}));
vi.mock(
  "@/features/terminal/ghostty/gpu/terminalVisuals",
  async (original) => ({
    ...(await original<
      typeof import("@/features/terminal/ghostty/gpu/terminalVisuals")
    >()),
    measureTerminalFont: async () => ({
      deviceCellWidth: 8,
      deviceCellHeight: 16,
      scale: 1,
      cellWidth: 8,
      cellHeight: 16,
      capHeight: 11,
      baseline: 12,
    }),
  }),
);
vi.mock("@/features/terminal/ghostty/webgl/WebGlCellRenderer", () => ({
  WebGlCellRenderer: class {
    configure() {}
    attach() {}
    resize() {}
    render() {}
    dispose() {}
  },
}));
vi.mock("../api", async (original) => ({
  ...(await original<typeof import("../api")>()),
  sendResize: async () => undefined,
  sendInput: async () => undefined,
}));

import { RemoteTerminal } from "../terminal/RemoteTerminal";

class Stream {
  static last: Stream | undefined;
  readyState = 1;
  listeners = new Map<string, (event: unknown) => void>();
  constructor() {
    Stream.last = this;
  }
  addEventListener(name: string, listener: (event: unknown) => void) {
    this.listeners.set(name, listener);
  }
  private sequence = 0;
  emit(name: string, data: string, lastEventId = String(++this.sequence)) {
    this.listeners.get(name)?.({ data, lastEventId });
  }
  close() {}
}

// What bash prints in block mode: no prompt text, only its marks.
const PROMPT = "\x1b]133;D;0\x1b\\\x1b]133;A\x1b\\\r\n\x1b]133;B\x1b\\";
const RUN = "\r\n\x1b]133;C;echo hi\x07";
const META = JSON.stringify({
  cols: 80,
  rows: 24,
  truncated: false,
  theme: null,
});
const LEAF = 71;
const mode = () => ghosttyBlocks(LEAF)?.getMode();

beforeAll(async () => {
  const file = await readFile(ghosttyWasmPath("ghostty-vt.wasm"));
  core.value = await TyllerGhostty.loadBytes(Uint8Array.from(file).buffer);
});
beforeEach(() => {
  Stream.last = undefined;
  vi.stubGlobal("EventSource", Stream);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});
afterEach(() => {
  disposeGhosttyBlocks(LEAF);
  vi.unstubAllGlobals();
});

async function open(snapshot: string) {
  Stream.last = undefined;
  const view = render(() => (
    <RemoteTerminal ptyId={9} leafId={LEAF} blocks app />
  ));
  await vi.waitFor(() => expect(Stream.last).toBeDefined());
  Stream.last!.emit("meta", META);
  Stream.last!.emit("snapshot", btoa(snapshot));
  return view;
}

it("tells the prompt of a Blocks tab when the shell is ready, runs and is ready again", async () => {
  const view = await open("");
  expect(mode()).toBe("plain");
  Stream.last!.emit("data", btoa(PROMPT));
  await vi.waitFor(() => expect(mode()).toBe("prompt"));
  Stream.last!.emit("data", btoa(RUN));
  await vi.waitFor(() => expect(mode()).toBe("running"));
  Stream.last!.emit("data", btoa(`hi\r\n${PROMPT}`));
  await vi.waitFor(() => expect(mode()).toBe("prompt"));
  await vi.waitFor(() =>
    expect(view.container.textContent).toContain("echo hi"),
  );
  view.unmount();
});

it("has the prompt and the blocks again when the tab opens again", async () => {
  (await open(PROMPT)).unmount();
  const view = await open(`${PROMPT}${RUN}hi\r\n${PROMPT}`);
  await vi.waitFor(() => expect(mode()).toBe("prompt"));
  await vi.waitFor(() =>
    expect(view.container.textContent).toContain("echo hi"),
  );
  view.unmount();
});

it("shares live bytes between activity and clipboard only once, across snapshots and control changes", async () => {
  const info = vi.spyOn(toast, "info").mockImplementation(() => "offer");
  const notify = vi.fn();
  const view = render(() => {
    const activity = { ...createTerminalActivity(), notify };
    return (
      <RemoteTerminal
        app
        typing
        focused
        ptyId={7}
        session="s"
        documentNonce="d"
        activity={activity}
      />
    );
  });
  await vi.waitFor(() => expect(Stream.last).toBeDefined());
  const stream = Stream.last!;
  const osc = (value: string) => `\x1b]${value}\x07`;
  const start =
    osc("5522;type=write") + osc("5522;type=wdata:mime=dGV4dC9wbGFpbg==;Yg==");
  const commit = osc("5522;type=wdata");
  const bytes = btoa(osc("9;ready") + osc("52;c;YQ==") + start + commit);
  stream.emit("control", "mine");
  stream.emit("snapshot", bytes, "5");
  expect(info).not.toHaveBeenCalled();
  expect(notify).not.toHaveBeenCalled();
  stream.emit("data", bytes, "6");
  stream.emit("data", bytes, "6");
  expect(info).toHaveBeenCalledTimes(2);
  expect(notify.mock.calls).toEqual([["ready"]]);
  stream.emit("data", btoa(start), "7");
  stream.emit("control", "other");
  stream.emit("data", bytes, "8");
  stream.emit("control", "mine");
  stream.emit("data", btoa(commit), "9");
  stream.emit("data", btoa(start), "10");
  stream.emit("snapshot", bytes, "11");
  stream.emit("data", btoa(commit), "12");
  view.unmount();
  stream.emit("data", bytes, "13");
  expect(info).toHaveBeenCalledTimes(2);
  expect(notify).toHaveBeenCalledTimes(2);
});
