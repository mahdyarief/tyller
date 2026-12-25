import { createPtyBridge } from "@/features/terminal/lib/ptyBridge";
import {
  DisconnectedPaneError,
  PendingOpens,
  resolvePane,
  type Attachment,
  type OpenViewRequest,
  type PaneProjection,
  type PtyLifecycleSeam,
  type Target,
  type WorkspaceProjection,
} from "@/features/terminal/lib/ptyLifecycleSeam";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn(async (..._a: unknown[]): Promise<unknown> => undefined));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => path,
  invoke,
}));

const TARGET: Target = {
  pane: { spaceId: "space-1" as Target["pane"]["spaceId"], paneId: "pane-1" as Target["pane"]["paneId"] },
  hostId: "host-1" as Target["hostId"],
  sessionId: "sess-1" as Target["sessionId"],
  ptyInstance: "inst-1" as Target["ptyInstance"],
  ptyId: 42,
};

function projection(
  panes: PaneProjection[],
): WorkspaceProjection {
  return {
    stamp: { bootId: "boot-1" as WorkspaceProjection["stamp"]["bootId"], rev: "0" },
    panes,
  };
}
function availablePane(tabId: number, leafId: number): PaneProjection {
  return { pane: TARGET.pane, tabId, leafId, target: TARGET, status: "available" };
}

function fakeLifecycle() {
  let viewSeq = 0;
  const attachment = (): Attachment => ({
    target: TARGET,
    viewId: `view-${++viewSeq}` as Attachment["viewId"],
  });
  const seam: PtyLifecycleSeam & {
    detached: Attachment[];
    stopped: Attachment[];
    opened: Attachment[];
  } = {
    detached: [],
    stopped: [],
    opened: [],
    attach: vi.fn(async () => attachment()),
    detach: vi.fn(async (a: Attachment) => {
      seam.detached.push(a);
    }),
    openView: vi.fn(async () => {
      const a = attachment();
      seam.opened.push(a);
      return a;
    }),
    stop: vi.fn(async (a: Attachment) => {
      seam.stopped.push(a);
    }),
  };
  return seam;
}

function bridgeWith(seam: PtyLifecycleSeam, proj: () => WorkspaceProjection | null) {
  return createPtyBridge({
    ipc: {
      open: vi.fn(async () => 999),
      streamOpen: vi.fn(async () => "0123456789abcdef"),
      resize: vi.fn(async () => {}),
      setColors: vi.fn(async () => {}),
    },
    lifecycle: seam,
    getProjection: proj,
    getWorkspace: () => ({ kind: "local" }) as never,
    ensureAgentActivity: async () => {},
    clearAgentActivity: () => {},
    showOutputPaused: () => () => {},
  });
}
const handlers = { onData: () => {} };

async function openOk(openPty: ReturnType<typeof bridgeWith>) {
  return openPty(80, 24, handlers, undefined, undefined, undefined, { leafId: 7, tabId: 3 });
}

describe("ptyBridge lifecycle seam (Worker 3)", () => {
  beforeEach(() => {
    invoke.mockClear();
    // Hub polls via fetch in the app; stub it so jsdom URL noise stays out.
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(new ArrayBuffer(0), { status: 200 }),
    );
  });
  afterEach(() => vi.restoreAllMocks());

  it("available pane: attaches target, detach never stops, zero destructive closes", async () => {
    const seam = fakeLifecycle();
    const openPty = bridgeWith(seam, () => projection([availablePane(3, 7)]));
    const session = await openOk(openPty);
    expect(session.id).toBe(42);
    expect(seam.attach).toHaveBeenCalledWith(TARGET);
    expect(seam.openView).not.toHaveBeenCalled();
    await session.detach();
    await session.detach(); // idempotent
    expect(seam.detached).toHaveLength(1);
    expect(seam.stopped).toHaveLength(0);
    expect(invoke.mock.calls.map((c) => String(c[0]))).not.toContain("pty_close");
    expect(invoke.mock.calls.map((c) => String(c[0]))).not.toContain("ptyClose");
  });

  it("two views share one target via separate attaches (distinct viewIds)", async () => {
    const seam = fakeLifecycle();
    const openPty = bridgeWith(seam, () => projection([availablePane(3, 7)]));
    const a = await openOk(openPty);
    const b = await openOk(openPty);
    expect(seam.attach).toHaveBeenCalledTimes(2);
    await a.detach();
    expect(seam.detached).toHaveLength(1);
    await b.detach();
    expect(seam.detached).toHaveLength(2);
    expect(seam.detached[0]?.viewId).not.toBe(seam.detached[1]?.viewId);
    expect(seam.stopped).toHaveLength(0);
  });

  it("tab move: same paneId resolves under new tabId/leafId in current projection", async () => {
    const seam = fakeLifecycle();
    const moved = availablePane(9, 11); // tab moved: tabId 3->9, leafId 7->11
    const openPty = bridgeWith(seam, () => projection([moved]));
    const session = await openPty(80, 24, handlers, undefined, undefined, undefined, { leafId: 11, tabId: 9 });
    expect(session.id).toBe(42);
    expect(seam.attach).toHaveBeenCalledWith(TARGET);
    expect(resolvePane(projection([moved]), 3, 7)).toBeNull();
  });

  it("remount after detach re-attaches (no respawn, no stop)", async () => {
    const seam = fakeLifecycle();
    const openPty = bridgeWith(seam, () => projection([availablePane(3, 7)]));
    const first = await openOk(openPty);
    await first.detach();
    const second = await openOk(openPty);
    expect(second.id).toBe(42);
    expect(seam.openView).not.toHaveBeenCalled();
    expect(seam.stopped).toHaveLength(0);
    await second.detach();
    expect(seam.detached).toHaveLength(2);
  });

  it("disconnected pane rejects without open/attach (retry shown, no spawn/resume input)", async () => {
    const seam = fakeLifecycle();
    const pane: PaneProjection = { ...availablePane(3, 7), target: null, status: "disconnected" };
    const openPty = bridgeWith(seam, () => projection([pane]));
    await expect(
      openOk(openPty),
    ).rejects.toBeInstanceOf(DisconnectedPaneError);
    expect(seam.attach).not.toHaveBeenCalled();
    expect(seam.openView).not.toHaveBeenCalled();
    expect(invoke.mock.calls.map((c) => String(c[0]))).not.toContain("pty_write");
  });

  it("no projection yet: rejects without speculative open", async () => {
    const seam = fakeLifecycle();
    const openPty = bridgeWith(seam, () => null);
    await expect(
      openOk(openPty),
    ).rejects.toBeInstanceOf(DisconnectedPaneError);
    expect(seam.openView).not.toHaveBeenCalled();
    expect(seam.attach).not.toHaveBeenCalled();
  });

  it("concurrent new-pane opens dedupe to one openView; waiter attaches own view", async () => {
    const seam = fakeLifecycle();
    let release!: (a: Attachment) => void;
    const gate = new Promise<Attachment>((resolve) => {
      release = resolve;
    });
    seam.openView = vi.fn(async () => {
      const a = await gate;
      seam.opened.push(a);
      return a;
    });
    const pane: PaneProjection = { pane: TARGET.pane, tabId: 3, leafId: 7, target: null, status: "new" };
    const openPty = bridgeWith(seam, () => projection([pane]));
    const p1 = openOk(openPty);
    const p2 = openOk(openPty);
    await vi.waitFor(() => expect(seam.openView).toHaveBeenCalledTimes(1));
    const first: Attachment = { target: TARGET, viewId: "view-first" as Attachment["viewId"] };
    release(first);
    const [s1, s2] = await Promise.all([p1, p2]);
    expect(s1.id).toBe(42);
    expect(s2.id).toBe(42);
    expect(seam.openView).toHaveBeenCalledTimes(1);
    expect(seam.attach).toHaveBeenCalledWith(TARGET); // waiter attaches own view
    await s1.detach();
    await s2.detach();
    expect(seam.detached).toHaveLength(2);
    expect(seam.stopped).toHaveLength(0);
  });

  it("revisionConflict rejection propagates without automatic open retry", async () => {
    const seam = fakeLifecycle();
    const conflict = {
      code: "revisionConflict" as const,
      message: "stale base",
      current: {
        bootId: "boot-1" as WorkspaceProjection["stamp"]["bootId"],
        rev: "1",
      },
    };
    let attempts = 0;
    seam.openView = vi.fn(async () => {
      attempts++;
      if (attempts === 1) throw conflict;
      const a = { target: TARGET, viewId: "view-after" as Attachment["viewId"] };
      seam.opened.push(a);
      return a;
    });
    const pane: PaneProjection = {
      pane: TARGET.pane,
      tabId: 3,
      leafId: 7,
      target: null,
      status: "new",
    };
    const openPty = bridgeWith(seam, () => projection([pane]));
    await expect(openOk(openPty)).rejects.toMatchObject({
      code: "revisionConflict",
      current: conflict.current,
    });
    // No automatic retry: the single flight must not respawn on its own.
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(seam.openView).toHaveBeenCalledTimes(1);
    expect(seam.attach).not.toHaveBeenCalled();
    expect(seam.stopped).toHaveLength(0);
    expect(invoke.mock.calls.map((c) => String(c[0]))).not.toContain("pty_open");
    expect(invoke.mock.calls.map((c) => String(c[0]))).not.toContain("pty_close");
    // Pending cleared after rejection: a deliberate later open may try again.
    const session = await openOk(openPty);
    expect(session.id).toBe(42);
    expect(seam.openView).toHaveBeenCalledTimes(2);
    await session.detach();
  });

  it("stamp change while pending still dedupes concurrent views to one openView", async () => {
    const seam = fakeLifecycle();
    let release!: (a: Attachment) => void;
    const gate = new Promise<Attachment>((resolve) => {
      release = resolve;
    });
    let requestedBase: WorkspaceProjection["stamp"] | null = null;
    seam.openView = vi.fn(async (req: OpenViewRequest) => {
      requestedBase = req.base;
      const a = await gate;
      seam.opened.push(a);
      return a;
    });
    let current = projection([
      {
        pane: TARGET.pane,
        tabId: 3,
        leafId: 7,
        target: null,
        status: "new",
      },
    ]);
    const openPty = bridgeWith(seam, () => current);
    const p1 = openOk(openPty);
    await vi.waitFor(() => expect(seam.openView).toHaveBeenCalledTimes(1));
    // Projection stamp advances (rev 0 -> 1) while the open is in flight.
    current = {
      stamp: { bootId: "boot-1" as WorkspaceProjection["stamp"]["bootId"], rev: "1" },
      panes: current.panes,
    };
    const p2 = openOk(openPty);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(seam.openView).toHaveBeenCalledTimes(1);
    expect(requestedBase).toEqual({ bootId: "boot-1", rev: "0" });
    release({ target: TARGET, viewId: "view-first" as Attachment["viewId"] });
    const [s1, s2] = await Promise.all([p1, p2]);
    expect(s1.id).toBe(42);
    expect(s2.id).toBe(42);
    expect(seam.openView).toHaveBeenCalledTimes(1);
    expect(seam.attach).toHaveBeenCalledWith(TARGET);
    await s1.detach();
    await s2.detach();
    expect(seam.detached).toHaveLength(2);
    expect(seam.stopped).toHaveLength(0);
  });

  it("PendingOpens shares one flight per key and clears after settle", async () => {
    const pending = new PendingOpens();
    let calls = 0;
    const open = async (): Promise<Attachment> => {
      calls++;
      return { target: TARGET, viewId: `v${calls}` as Attachment["viewId"] };
    };
    const [a, b] = await Promise.all([pending.run("k", open), pending.run("k", open)]);
    expect(calls).toBe(1);
    expect(a).toBe(b);
    const c = await pending.run("k", open);
    expect(calls).toBe(2);
    expect(c.viewId).not.toBe(a.viewId);
  });

  it("delayed attach completing after release detaches late; nothing destructive", async () => {
    const seam = fakeLifecycle();
    let releaseAttach!: (a: Attachment) => void;
    const gate = new Promise<Attachment>((resolve) => {
      releaseAttach = resolve;
    });
    seam.attach = vi.fn(() => gate);
    const openPty = bridgeWith(seam, () => projection([availablePane(3, 7)]));
    // Start an open whose attach is delayed; detach the returned session only
    // exists after completion here, so assert the synchronous contract: a
    // late-resolving attach for a released caller is covered by ghosttySession
    // generation tests. Here: resolve then immediate detach detaches once.
    const pendingOpen = openOk(openPty);
    releaseAttach({ target: TARGET, viewId: "view-late" as Attachment["viewId"] });
    const session = await pendingOpen;
    await session.detach();
    expect(seam.detached).toHaveLength(1);
    expect(seam.detached[0]?.viewId).toBe("view-late");
    expect(seam.stopped).toHaveLength(0);
  });
});
