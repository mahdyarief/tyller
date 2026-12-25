import { leaveToMonitor } from "@/features/web-remote/leaveToMonitor";
import { toastEntries } from "@/ui/toast";
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RemoteError } from "../api";
import {
  createRemoteTabActions,
  createTabsSnapshot,
  parseSnapshot,
  type RemoteTab,
} from "../tabs";

const coreMock = vi.hoisted(() => ({
  stamp: { bootId: "b1", rev: "1" } as { bootId: string; rev: string },
  calls: [] as Array<{ command: unknown; base: unknown }>,
  workspaceCommand: { mockClear: () => undefined } as unknown as ReturnType<
    typeof vi.fn
  >,
}));

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke,
}));
vi.mock("@/core/commands", async () => {
  const { RemoteError } = await import("../api");
  coreMock.workspaceCommand = vi.fn(async (command: unknown, base: unknown) => {
    coreMock.calls.push({ command, base });
    if (coreMock.calls.length === 1) {
      throw new RemoteError(409, "base rev is stale", "stale_revision");
    }
    return {};
  });
  return {
    commands: { workspaceCommand: coreMock.workspaceCommand },
    renderedWorkspaceStamp: () => coreMock.stamp,
  };
});

class FakeEventSource {
  static instances: FakeEventSource[] = [];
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
  emit(name: string, data: unknown) {
    for (const cb of this.listeners.get(name) ?? []) cb({ data });
  }
  close() {
    this.closed = true;
    this.readyState = 2;
  }
}

function tab(id: number, title: string): RemoteTab {
  return {
    window: "main",
    id,
    title,
    kind: "terminal",
    panes: [{ leafId: id, ptyId: id, active: true }],
  } as RemoteTab;
}

afterEach(() => {
  FakeEventSource.instances = [];
  vi.unstubAllGlobals();
});

describe("parseSnapshot", () => {
  it("rejects unsafe version", () => {
    expect(
      parseSnapshot(JSON.stringify({ version: 1.5, tabs: [] })),
    ).toBeNull();
    expect(
      parseSnapshot(JSON.stringify({ version: 3, tabs: [] }))?.version,
    ).toBe(3);
  });
});

describe("createTabsSnapshot (scoped feeds, document nonce)", () => {
  it("connects with ?document= nonce and updates from its own feed only", () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    const view = createRoot((dispose) => {
      const tabs = createTabsSnapshot();
      return { tabs, dispose };
    });
    const source = FakeEventSource.instances[0]!;
    expect(source.url).toMatch(/^\/api\/tabs\?document=[0-9a-f]{32}$/);
    source.emit("tabs", JSON.stringify({ version: 1, tabs: [tab(1, "one")] }));
    flush();
    expect(view.tabs.snapshot()?.version).toBe(1);
    expect(view.tabs.snapshot()?.tabs[0]?.title).toBe("one");
    expect(view.tabs.status()).toBe("live");
    source.emit(
      "tabs",
      JSON.stringify({ version: 2, tabs: [tab(1, "one"), tab(2, "two")] }),
    );
    flush();
    expect(view.tabs.snapshot()?.tabs).toHaveLength(2);
    expect(view.tabs.nonce()).toMatch(/^[0-9a-f]{32}$/);
    view.dispose();
  });

  it("refresh discards stale events from the old feed", () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    const view = createRoot((dispose) => {
      const tabs = createTabsSnapshot();
      return { tabs, dispose };
    });
    const first = FakeEventSource.instances[0]!;
    view.tabs.refresh();
    const second = FakeEventSource.instances[1]!;
    first.emit(
      "tabs",
      JSON.stringify({ version: 99, tabs: [tab(9, "stale")] }),
    );
    second.emit(
      "tabs",
      JSON.stringify({ version: 2, tabs: [tab(1, "fresh")] }),
    );
    flush();
    expect(view.tabs.snapshot()?.tabs[0]?.title).toBe("fresh");
    view.dispose();
  });

  it("authenticated denied stream is stable: probes once, no reconnect loop", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    (FakeEventSource as unknown as { CLOSED: number }).CLOSED = 2;
    const me = vi.fn(async () => ({ status: 200 }));
    vi.stubGlobal("fetch", me);
    const view = createRoot((dispose) => ({
      tabs: createTabsSnapshot(),
      dispose,
    }));
    const source = FakeEventSource.instances[0]!;
    source.readyState = 2;
    source.emit("error", "");
    source.emit("error", "");
    await vi.waitFor(() => expect(view.tabs.status()).toBe("denied"));
    expect(me).toHaveBeenCalledTimes(1);
    expect(me).toHaveBeenCalledWith("/api/me", { credentials: "same-origin" });
    // No second EventSource was opened for the denied stream: the
    // monitor stays in its denied state instead of reloading looping.
    expect(FakeEventSource.instances).toHaveLength(1);
    expect(view.tabs.snapshot()).toBeNull();
    view.dispose();
  });

  it("401 on the session probe surfaces revoked for the pairing return", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    (FakeEventSource as unknown as { CLOSED: number }).CLOSED = 2;
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => ({ status: 401 })),
    );
    const view = createRoot((dispose) => ({
      tabs: createTabsSnapshot(),
      dispose,
    }));
    const source = FakeEventSource.instances[0]!;
    source.readyState = 2;
    source.emit("error", "");
    await vi.waitFor(() => expect(view.tabs.status()).toBe("revoked"));
    expect(FakeEventSource.instances).toHaveLength(1);
    view.dispose();
  });

  it("401/closed stream surfaces revoked", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    (FakeEventSource as unknown as { CLOSED: number }).CLOSED = 2;
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => ({ status: 401 })),
    );
    const view = createRoot((dispose) => {
      const tabs = createTabsSnapshot();
      return { tabs, dispose };
    });
    const source = FakeEventSource.instances[0]!;
    source.readyState = 2;
    source.emit("error", "");
    await vi.waitFor(() => expect(view.tabs.status()).toBe("revoked"));
    view.dispose();
  });
});

const plainStale = {
  code: "stale_revision",
  message: "base rev is stale",
  version: 0,
};
function setMockBehavior(fn: (calls: unknown[]) => void) {
  (
    coreMock.workspaceCommand as unknown as ReturnType<typeof vi.fn>
  ).mockImplementation(async (command: unknown, base: unknown) => {
    coreMock.calls.push({ command, base });
    fn(coreMock.calls);
    return {};
  });
}
describe("focusTab workspace stamp retry (plain-object stale_revision from runtime)", () => {
  it("waits for fresh stamp and retries when first rejection is plain JSON {code:stale_revision}", async () => {
    coreMock.stamp = { bootId: "b1", rev: "4" };
    coreMock.calls = [];
    const reportError = vi.fn();
    setMockBehavior((calls) => {
      if (calls.length === 1) throw plainStale;
    });
    const tabs = {
      snapshot: () => ({ version: 1, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    } as never;
    const actions = createRemoteTabActions(
      tabs,
      { session: { id: "s1" }, documentNonce: "n1" } as never,
      () => "space1",
      () => [1],
      reportError,
      () => 1,
      () => coreMock.stamp as never,
    );
    actions.focusTab(7);
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(1));
    coreMock.stamp = { bootId: "b1", rev: "6" };
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(2));
    expect(coreMock.calls[1]!.base).toEqual({ bootId: "b1", rev: "6" });
    expect(reportError).not.toHaveBeenCalled();
  });
  it("bounded: always plain stale -> reportError once, exactly 4 attempts (1 + 3 retries)", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    const reportError = vi.fn();
    setMockBehavior(() => {
      throw plainStale;
    });
    const tabs = {
      snapshot: () => ({ version: 1, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    } as never;
    const actions = createRemoteTabActions(
      tabs,
      { session: { id: "s1" }, documentNonce: "n1" } as never,
      () => "space1",
      () => [1],
      reportError,
      () => 1,
      () => coreMock.stamp as never,
    );
    actions.focusTab(9);
    // Each stale rejection bumps the rendered stamp before the next attempt.
    for (let rev = 2; rev <= 4; rev += 1) {
      await vi.waitFor(() => expect(coreMock.calls).toHaveLength(rev - 1));
      coreMock.stamp = { bootId: "b1", rev: String(rev) };
    }
    await vi.waitFor(() => expect(reportError).toHaveBeenCalledTimes(1));
    expect(coreMock.calls).toHaveLength(4);
    expect(coreMock.calls.map((c) => (c.base as { rev: string }).rev)).toEqual([
      "1",
      "2",
      "3",
      "4",
    ]);
  });
  it("two successive plain stale conflicts recover on the third revision (rev 4 -> 409, rev 5 -> 409, rev 6 -> 200)", async () => {
    coreMock.stamp = { bootId: "b1", rev: "4" };
    coreMock.calls = [];
    const reportError = vi.fn();
    setMockBehavior((calls) => {
      if (calls.length <= 2) throw plainStale;
    });
    const tabs = {
      snapshot: () => ({ version: 1, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    } as never;
    const actions = createRemoteTabActions(
      tabs,
      { session: { id: "s1" }, documentNonce: "n1" } as never,
      () => "space1",
      () => [1],
      reportError,
      () => 1,
      () => coreMock.stamp as never,
    );
    actions.focusTab(11);
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(1));
    expect(coreMock.calls[0]!.base).toEqual({ bootId: "b1", rev: "4" });
    coreMock.stamp = { bootId: "b1", rev: "5" };
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(2));
    expect(coreMock.calls[1]!.base).toEqual({ bootId: "b1", rev: "5" });
    coreMock.stamp = { bootId: "b1", rev: "6" };
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(3));
    expect(coreMock.calls[2]!.base).toEqual({ bootId: "b1", rev: "6" });
    expect(coreMock.calls[2]!.command).toEqual({ kind: "focusTab", tabId: 11 });
    expect(reportError).not.toHaveBeenCalled();
  });
});
describe("focusTab workspace stamp retry (409 stale_revision)", () => {
  it("retries once with the fresh stamp and succeeds", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    coreMock.workspaceCommand.mockClear();
    setMockBehavior((calls) => {
      if (calls.length === 1)
        throw new RemoteError(409, "base rev is stale", "stale_revision");
    });
    const reportError = vi.fn();
    const context = { session: { id: "s1" }, documentNonce: "n1" } as never;
    const tabs = {
      snapshot: () => ({ version: 1, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    } as never;
    const actions = createRemoteTabActions(
      tabs,
      context,
      () => "space1",
      () => [1],
      reportError,
      () => 1,
      () => coreMock.stamp as never,
    );
    actions.focusTab(5);
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(1));
    coreMock.stamp = { bootId: "b1", rev: "2" };
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(2));
    expect(coreMock.calls[0]).toEqual({
      command: { kind: "focusTab", tabId: 5 },
      base: { bootId: "b1", rev: "1" },
    });
    expect(coreMock.calls[1]).toEqual({
      command: { kind: "focusTab", tabId: 5 },
      base: { bootId: "b1", rev: "2" },
    });
    expect(reportError).not.toHaveBeenCalled();
  });
});
describe("newTab pending auto-focus (PTY gate)", () => {
  it("waits for the PTY-bearing snapshot before focusing a new terminal tab", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify({ tabId: 42 }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          }),
      ),
    );
    coreMock.stamp = { bootId: "b1", rev: "6" };
    coreMock.calls = [];
    const reportError = vi.fn();
    setMockBehavior(() => undefined);
    let controls: {
      setTabIds: (ids: number[]) => void;
      setSnapshotTab: (t: RemoteTab) => void;
    } | null = null;
    const view = createRoot((dispose) => {
      const [tabIdsSig, setTabIdsSig] = createSignal<number[]>([]);
      const [snapshotTabSig, setSnapshotTabSig] = createSignal<RemoteTab>({
        window: "main",
        id: 42,
        title: "shell",
        kind: "terminal",
        panes: [{ leafId: 42, ptyId: null, active: true }],
      } as RemoteTab);
      controls = { setTabIds: setTabIdsSig, setSnapshotTab: setSnapshotTabSig };
      const tabs = {
        snapshot: () => ({ version: 1, tabs: [snapshotTabSig()] }),
        status: () => "live",
        nonce: () => "n1",
        refresh: vi.fn(),
        retry: vi.fn(),
      };
      const actions = createRemoteTabActions(
        tabs as never,
        { session: { id: "s1" }, documentNonce: "n1" } as never,
        () => "space1",
        () => tabIdsSig(),
        reportError,
        () => 1,
        () => coreMock.stamp as never,
        () => snapshotTabSig().panes?.some((p) => p.ptyId !== null) ?? false,
      );
      actions.newTab("terminal");
      return { dispose };
    });
    // Tab exists at rev 5 but has no PTY yet: must not focus yet.
    controls!.setTabIds([42]);
    flush();
    await new Promise((resolve) => setTimeout(resolve, 60));
    flush();
    expect(coreMock.calls).toHaveLength(0);
    // PTY attach at rev 6: now focus fires with the final stamp.
    coreMock.stamp = { bootId: "b1", rev: "6" };
    controls!.setSnapshotTab({
      window: "main",
      id: 42,
      title: "shell",
      kind: "terminal",
      panes: [{ leafId: 42, ptyId: 42, active: true }],
    } as RemoteTab);
    flush();
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(1));
    expect(coreMock.calls[0]).toEqual({
      command: { kind: "focusTab", tabId: 42 },
      base: { bootId: "b1", rev: "6" },
    });
    expect(reportError).not.toHaveBeenCalled();
    view.dispose();
  });
  it("non-terminal (blocks) new tab focuses without the PTY gate", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify({ tabId: 43 }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          }),
      ),
    );
    coreMock.stamp = { bootId: "b1", rev: "5" };
    coreMock.calls = [];
    const reportError = vi.fn();
    setMockBehavior(() => undefined);
    const snapshotTab: RemoteTab = {
      window: "main",
      id: 43,
      title: "board",
      kind: "blocks",
      mode: "blocks",
    } as RemoteTab;
    const tabs = {
      snapshot: () => ({ version: 1, tabs: [snapshotTab] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    } as never;
    const view = createRoot((dispose) => {
      const actions = createRemoteTabActions(
        tabs,
        { session: { id: "s1" }, documentNonce: "n1" } as never,
        () => "space1",
        () => [43],
        reportError,
        () => 1,
        () => coreMock.stamp as never,
        () => false,
      );
      actions.newTab("blocks");
      return { dispose };
    });
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(1));
    expect(coreMock.calls[0]!.command).toEqual({ kind: "focusTab", tabId: 43 });
    expect(reportError).not.toHaveBeenCalled();
    view.dispose();
  });
});

describe("closeTab confirmation and error propagation", () => {
  it("rejects with confirmation_required without retrying", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    const reportError = vi.fn();
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        new Response(JSON.stringify({ code: "confirmation_required", message: "needs confirm" }), {
          status: 409,
          headers: { "Content-Type": "application/json" },
        }),
      ),
    );
    const tabs = {
      snapshot: () => ({ version: 1, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    } as never;
    const actions = createRemoteTabActions(
      tabs,
      { session: { id: "s1" }, documentNonce: "n1" } as never,
      () => "space1",
      () => [1],
      reportError,
      () => 1,
      () => coreMock.stamp as never,
    );
    await expect(actions.closeTab(1)).rejects.toMatchObject({
      code: "confirmation_required",
    });
    expect(reportError).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it("propagates other errors to the caller (caller reports once)", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    const reportError = vi.fn();
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        new Response(JSON.stringify({ code: "boom", message: "nope" }), {
          status: 500,
          headers: { "Content-Type": "application/json" },
        }),
      ),
    );
    const tabs = {
      snapshot: () => ({ version: 1, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    } as never;
    const actions = createRemoteTabActions(
      tabs,
      { session: { id: "s1" }, documentNonce: "n1" } as never,
      () => "space1",
      () => [1],
      reportError,
      () => 1,
      () => coreMock.stamp as never,
    );
    await expect(actions.closeTab(2)).rejects.toMatchObject({ code: "boom" });
    expect(reportError).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it("retries stale revision and succeeds", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    const reportError = vi.fn();
    let ver = 1;
    let n = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        n += 1;
        if (n === 1) {
          return new Response(JSON.stringify({ code: "stale_revision", message: "stale" }), {
            status: 409,
            headers: { "Content-Type": "application/json" },
          });
        }
        return new Response(JSON.stringify({ tabId: null }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }),
    );
    const tabs = {
      snapshot: () => ({ version: ver, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(() => { ver = 2; }),
      retry: vi.fn(),
    } as never;
    const actions = createRemoteTabActions(
      tabs,
      { session: { id: "s1" }, documentNonce: "n1" } as never,
      () => "space1",
      () => [1],
      reportError,
      () => ver,
      () => coreMock.stamp as never,
    );
    const p = actions.closeTab(3);
    await expect(p).resolves.toBeNull();
    expect(n).toBe(2);
    expect(reportError).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });
});

it("hands the page's spaces back before the monitor, unless tabs must stay", async () => {
  const dispose = createRoot((end) => {
    createRemoteTabActions(
      { tabs: () => [], version: () => 1 } as never,
      { session: { id: "s1" }, documentNonce: "n1" } as never,
      () => "space1",
      () => [],
      () => undefined,
    );
    return end;
  });
  const navigate = vi.fn();
  invoke.mockResolvedValueOnce(2).mockResolvedValueOnce(0);
  await expect(leaveToMonitor(navigate)).resolves.toBe(false);
  expect(navigate).not.toHaveBeenCalled();
  expect(toastEntries().map((entry) => entry.notification.title)).toContain(
    "Save or close 2 tab(s) first",
  );
  await expect(leaveToMonitor(navigate)).resolves.toBe(true);
  expect(invoke).toHaveBeenLastCalledWith("workspace_leave_page");
  expect(navigate).toHaveBeenCalledWith("/monitor");
  dispose();
});

it("sends quick tab actions one at a time and waits while there is no version", async () => {
  let version: number | null = 1;
  const sent: Array<string | null> = [];
  let open = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (_url: string, init: RequestInit) => {
      expect(++open).toBe(1);
      sent.push(new Headers(init.headers).get("X-Tyller-Version"));
      await new Promise((resolve) => setTimeout(resolve, 5));
      open -= 1;
      version = null;
      setTimeout(() => (version = sent.length + 1), 30);
      return new Response(JSON.stringify({ tabId: null }), {
        headers: { "Content-Type": "application/json" },
      });
    }),
  );
  const reportError = vi.fn();
  const actions = createRemoteTabActions(
    { nonce: () => "n1", snapshot: () => null, refresh: vi.fn() } as never,
    { session: { id: "s1" }, documentNonce: "n1" } as never,
    () => "space1",
    () => [1],
    reportError,
    () => version,
  );
  await Promise.all([1, 2, 3].map((id) => actions.closeTab(id)));
  expect(sent).toEqual(["1", "2", "3"]);
  expect(reportError).not.toHaveBeenCalled();
  vi.unstubAllGlobals();
});

describe("inputPending until the target tab renders", () => {
  const tabsStub = () =>
    ({
      snapshot: () => ({ version: 1, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    }) as never;

  it("is true immediately on focusTab to another tab, stays true after success until that tab is active", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    setMockBehavior(() => undefined);
    const view = createRoot((dispose) => {
      const [active, setActive] = createSignal<number | undefined>(1);
      const reportError = vi.fn();
      const actions = createRemoteTabActions(
        tabsStub(),
        { session: { id: "s1" }, documentNonce: "n1" } as never,
        () => "space1",
        () => [1, 7],
        reportError,
        () => 1,
        () => coreMock.stamp as never,
        () => true,
        () => active(),
      );
      return { actions, reportError, setActive, dispose };
    });
    view.actions.focusTab(7);
    expect(view.actions.inputPending()).toBe(true);
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(1));
    flush();
    expect(view.actions.allowInput(Uint8Array.of(101))).toBe(false);
    // Request succeeded, but the target tab has not rendered as active yet.
    expect(view.actions.inputPending()).toBe(true);
    view.setActive(7);
    flush();
    expect(view.actions.inputPending()).toBe(false);
    expect(view.actions.allowInput(Uint8Array.of(99))).toBe(false);
    expect(view.actions.allowInput(Uint8Array.of(13))).toBe(false);
    expect(view.actions.allowInput(Uint8Array.of(101))).toBe(true);
    expect(view.reportError).not.toHaveBeenCalled();
    view.dispose();
  });

  it("retries when a live stamp changes in place during dispatch", async () => {
    coreMock.stamp = { bootId: "b1", rev: "8" };
    coreMock.calls = [];
    setMockBehavior((calls) => {
      if (calls.length === 1) {
        coreMock.stamp.rev = "9";
        throw plainStale;
      }
    });
    const view = createRoot((dispose) => ({
      dispose,
      actions: createRemoteTabActions(
        tabsStub(),
        { session: { id: "s1" } } as never,
        () => "space1",
        () => [1, 7],
        vi.fn(),
      ),
    }));
    view.actions.focusTab(7);
    await vi.waitFor(() => expect(coreMock.calls.map(({ base }) => base)).toEqual([
      { bootId: "b1", rev: "8" },
      { bootId: "b1", rev: "9" },
    ]));
    expect(view.actions.inputPending()).toBe(false);
    view.dispose();
  });

  it("restores input after a definitive focusTab failure", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    setMockBehavior(() => {
      throw new Error("boom");
    });
    const view = createRoot((dispose) => {
      const [active, setActive] = createSignal<number | undefined>(1);
      const reportError = vi.fn();
      const actions = createRemoteTabActions(
        tabsStub(),
        { session: { id: "s1" }, documentNonce: "n1" } as never,
        () => "space1",
        () => [1, 7],
        reportError,
        () => 1,
        () => coreMock.stamp as never,
        () => true,
        () => active(),
      );
      return { actions, reportError, setActive, dispose };
    });
    view.actions.focusTab(7);
    expect(view.actions.inputPending()).toBe(true);
    await vi.waitFor(() => expect(view.reportError).toHaveBeenCalledTimes(1));
    await vi.waitFor(() => expect(view.actions.inputPending()).toBe(false));
    view.dispose();
  });

  it("is pending for a new terminal tab until it becomes active", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify({ tabId: 42 }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          }),
      ),
    );
    coreMock.stamp = { bootId: "b1", rev: "6" };
    coreMock.calls = [];
    setMockBehavior(() => undefined);
    const view = createRoot((dispose) => {
      const [active, setActive] = createSignal<number | undefined>(1);
      const reportError = vi.fn();
      const tabs = {
        snapshot: () => ({
          version: 1,
          tabs: [
            {
              window: "main",
              id: 42,
              title: "shell",
              kind: "terminal",
              panes: [{ leafId: 42, ptyId: 42, active: true }],
            } as RemoteTab,
          ],
        }),
        status: () => "live",
        nonce: () => "n1",
        refresh: vi.fn(),
        retry: vi.fn(),
      } as never;
      const actions = createRemoteTabActions(
        tabs,
        { session: { id: "s1" }, documentNonce: "n1" } as never,
        () => "space1",
        () => [42],
        reportError,
        () => 1,
        () => coreMock.stamp as never,
        () => true,
        () => active(),
      );
      actions.newTab("terminal");
      return { actions, reportError, setActive, dispose };
    });
    await vi.waitFor(() => expect(coreMock.calls).toHaveLength(1));
    flush();
    expect(view.actions.inputPending()).toBe(true);
    view.setActive(42);
    flush();
    expect(view.actions.inputPending()).toBe(false);
    expect(view.reportError).not.toHaveBeenCalled();
    view.dispose();
  });
});

describe("a tab that is gone", () => {
  const gone = { code: "tab_gone", message: "That tab is already closed." };
  const stale = { code: "stale_revision", message: "base rev is stale" };
  const make = (active: () => number | undefined = () => 1) => {
    const reportError = vi.fn();
    const tabs = {
      snapshot: () => ({ version: 1, tabs: [] }),
      status: () => "live",
      nonce: () => "n1",
      refresh: vi.fn(),
      retry: vi.fn(),
    } as never;
    const actions = createRemoteTabActions(
      tabs,
      { session: { id: "s1" }, documentNonce: "n1" } as never,
      () => "space1",
      () => [1],
      reportError,
      () => 1,
      () => coreMock.stamp as never,
      undefined,
      active,
    );
    return { actions, reportError };
  };

  it("focusTab after another page closed it: refused as stale, then gone, and input opens again", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    coreMock.workspaceCommand.mockImplementation(
      async (command: unknown, base: unknown) => {
        coreMock.calls.push({ command, base });
        if (coreMock.calls.length > 1) throw gone;
        coreMock.stamp = { bootId: "b1", rev: "2" };
        throw stale;
      },
    );
    const { actions, reportError } = make();
    actions.focusTab(7);
    expect(actions.inputPending()).toBe(true);
    // The app's reporter stays silent for this code (reportError.test.ts).
    await vi.waitFor(() => expect(reportError).toHaveBeenCalledWith(gone));
    expect(coreMock.calls).toHaveLength(2);
    await vi.waitFor(() => expect(actions.inputPending()).toBe(false));
  });

  it("focusTab is not sent again to a restarted host, where the id may be another tab", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    coreMock.calls = [];
    coreMock.workspaceCommand.mockImplementation(
      async (command: unknown, base: unknown) => {
        coreMock.calls.push({ command, base });
        coreMock.stamp = { bootId: "b2", rev: "1" };
        throw stale;
      },
    );
    const { actions, reportError } = make();
    actions.focusTab(7);
    await vi.waitFor(() => expect(actions.inputPending()).toBe(false));
    expect(coreMock.calls).toHaveLength(1);
    expect(reportError).not.toHaveBeenCalled();
  });

  it("closing names the host it saw the tab on, and rejects with the code", async () => {
    coreMock.stamp = { bootId: "b1", rev: "1" };
    const fetch = vi.fn(async (_url: string, _init: RequestInit) =>
      Response.json(gone, { status: 404 }),
    );
    vi.stubGlobal("fetch", fetch);
    const { actions } = make();
    const closing = actions.closeTab(7);
    // A restart while the close still waits must not change what it names.
    coreMock.stamp = { bootId: "b2", rev: "1" };
    await expect(closing).rejects.toMatchObject({ code: "tab_gone" });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(JSON.parse(String(fetch.mock.calls[0]![1].body))).toMatchObject({
      tabId: 7,
      bootId: "b1",
    });
    vi.unstubAllGlobals();
  });
});
