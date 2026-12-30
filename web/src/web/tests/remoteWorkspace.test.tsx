// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import {
  resolveRemoteContext,
  resolveRemoteWorkspace,
} from "@/core/remoteResolve";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { useExplorer } from "@/features/explorer/useExplorer";
import {
  cleanup,
  fireEvent,
  render,
  screen,
} from "@solidjs/testing-library";
import { render as mount } from "@solidjs/web";
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  type Device,
  documentQuery,
  normalizeDevice,
  RemoteError,
  requestTabAction,
  sendInput,
  sendResize,
} from "../api";
import RemoteApp, { UNASSIGNED_MESSAGE } from "../RemoteApp";
import { createTabsSnapshot } from "../tabs";
import { NO_MODS, TypingBar } from "../terminal/TypingBar";

const read = (p: string) => readFileSync(p, "utf8");

const coreMocks = vi.hoisted(() => ({
  explorerOpen: vi.fn(async () => "root-1"),
  explorerSetPreferences: vi.fn(async () => null),
  explorerSetExpanded: vi.fn(async () => null),
  explorerRefresh: vi.fn(async () => null),
}));

vi.mock("@/core/commands", () => ({ commands: coreMocks }));
vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => "tok-1",
  useTopic: (name: string) => ({
    get value() {
      return name.endsWith(":meta")
        ? { root: "/home/ada/code", expanded: [] }
        : {};
    },
  }),
}));

const terminalProps = vi.hoisted(() => ({
  last: null as Record<string, unknown> | null,
}));
vi.mock("../terminal/RemoteTerminal", () => ({
  RemoteTerminal: (props: Record<string, unknown>) => {
    terminalProps.last = props;
    return (
      <div
        data-testid="remote-terminal"
        data-pty={String(props.ptyId)}
        data-typing={String(props.typing)}
        data-resize={String(props.canResize)}
        data-nonce={String(props.documentNonce)}
      />
    );
  },
}));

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
  emit(name: string, data: unknown) {
    for (const cb of this.listeners.get(name) ?? []) {
      cb({ data });
    }
  }
  close() {
    this.closed = true;
    this.readyState = 2;
  }
}

function jsonResponse(status: number, body: unknown): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: "",
    json: async () => body,
    text: async () =>
      typeof body === "string" ? body : JSON.stringify(body),
  } as unknown as Response;
}

function device(overrides: Partial<Device> = {}, grant: Partial<Device["grant"]> = {}): Device {
  return normalizeDevice({
    id: "d1",
    name: "phone",
    assigned: overrides.assigned ?? true,
    grant: {
      input: grant.input ?? true,
      tabs: grant.tabs ?? true,
      app: grant.app ?? true,
    },
  });
}

function remoteTab(
  id: number,
  title: string,
  spaceId: string,
  spaceName: string,
  ptyId: number | null,
) {
  return {
    window: "main",
    id,
    kind: "terminal",
    title,
    spaceId,
    spaceName,
    workspace: { key: "local", label: "Local" },
    mode: "terminal",
    panes: [{ leafId: id * 10, ptyId, active: true }],
  };
}

afterEach(() => {
  cleanup();
  FakeEventSource.instances = [];
  setRemoteContext(null);
  terminalProps.last = null;
  delete (globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__;
  delete (globalThis as { __TYLLER_REMOTE_READY__?: Promise<unknown> })
    .__TYLLER_REMOTE_READY__;
  vi.unstubAllGlobals();
  coreMocks.explorerOpen.mockClear();
  coreMocks.explorerSetPreferences.mockClear();
});

describe("device normalization and unassigned guidance", () => {
  it("adds assigned and keeps missing grant flags false", () => {
    expect(
      normalizeDevice({ id: "1", name: "x", grant: {}, assigned: false }),
    ).toEqual({
      id: "1",
      name: "x",
      grant: { input: false, tabs: false, app: false },
      assigned: false,
    });
    expect(normalizeDevice({ id: "1", name: "x", grant: {} }).assigned).toBe(
      true,
    );
  });

  it("shows the exact unassigned message plus Retry and retries with a fresh nonce", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    const me = vi.fn(async () =>
      jsonResponse(200, {
        id: "d1",
        name: "phone",
        grant: { input: false, tabs: false, app: false },
        assigned: true,
      }),
    );
    vi.stubGlobal("fetch", me);
    const onDeviceRefresh = vi.fn();
    render(() => (
      <RemoteApp
        device={device({ assigned: false }, { input: false, tabs: false, app: false })}
        onDeviceRefresh={onDeviceRefresh}
      />
    ));
    flush();
    expect(document.body.textContent).toContain(UNASSIGNED_MESSAGE);
    expect(UNASSIGNED_MESSAGE).toBe(
      "No spaces assigned. Ask the desktop owner to grant access.",
    );
    // Empty input grant: no Type/Fit controls.
    expect(screen.queryByRole("button", { name: "Type" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Fit" })).toBeNull();

    const first = FakeEventSource.instances[0]!;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await vi.waitFor(() => expect(onDeviceRefresh).toHaveBeenCalledOnce());
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(2));
    expect(FakeEventSource.instances[1]!.url).not.toBe(first.url);
    expect(FakeEventSource.instances[1]!.url).toMatch(
      /\/api\/tabs\?document=[0-9a-f]{32}$/,
    );
  });
});

describe("createTabsSnapshot (app session, access events, 410 reopen)", () => {
  it("binds the app session and document nonce on SSE", () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    const nonce = "c".repeat(32);
    const view = createRoot((dispose) => ({
      tabs: createTabsSnapshot({ session: "sess-1", documentNonce: nonce }),
      dispose,
    }));
    const source = FakeEventSource.instances[0]!;
    expect(source.url).toBe(`/api/tabs?document=${nonce}&session=sess-1`);
    view.tabs.refresh();
    expect(FakeEventSource.instances[1]!.url).toBe(source.url);
    view.dispose();
  });

  it("handles access unauthenticated -> revoked and grant_changed -> unassigned", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    const fetchMock = vi.fn(async () =>
      jsonResponse(200, { id: "d1", name: "phone", assigned: false }),
    );
    vi.stubGlobal("fetch", fetchMock);
    const view = createRoot((dispose) => ({
      tabs: createTabsSnapshot({ session: "sess-1" }),
      dispose,
    }));
    const source = FakeEventSource.instances[0]!;
    source.emit(
      "tabs",
      JSON.stringify({ version: 1, tabs: [remoteTab(1, "one", "s1", "alpha", 7)] }),
    );
    flush();
    expect(view.tabs.status()).toBe("live");
    expect(view.tabs.snapshot()?.version).toBe(1);

    source.emit("access", JSON.stringify({ code: "grant_changed" }));
    await vi.waitFor(() => expect(view.tabs.status()).toBe("unassigned"));
    expect(view.tabs.snapshot()).toBeNull();
    expect(source.closed).toBe(true);
    // Stable unassigned: one probe, no reconnect loop.
    expect(FakeEventSource.instances).toHaveLength(1);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    view.dispose();
  });

  it("401 probe surfaces revoked without a reload loop", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => jsonResponse(401, { code: "unauthenticated" })),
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

  it("reopens on expired stream (assigned=true probe) with a fresh nonce", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        jsonResponse(200, { id: "d1", name: "phone", assigned: true }),
      ),
    );
    const view = createRoot((dispose) => ({
      tabs: createTabsSnapshot(),
      dispose,
    }));
    const first = FakeEventSource.instances[0]!;
    first.readyState = 2;
    first.emit("error", "");
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(2));
    expect(FakeEventSource.instances[1]!.url).not.toBe(first.url);
    expect(view.tabs.nonce()).toMatch(/^[0-9a-f]{32}$/);
    view.dispose();
  });
});

describe("api writes (version, document, session, parsed tabId)", () => {
  it("requestTabAction sends version/document/session and returns tabId", async () => {
    const fn = vi.fn(async () =>
      jsonResponse(200, { ok: true, tabId: 21 }),
    );
    vi.stubGlobal("fetch", fn);
    const tabId = await requestTabAction(
      { action: "close", window: "main", spaceId: "s1", tabId: 21 },
      7,
      "doc-1",
      "sess-1",
    );
    expect(tabId).toBe(21);
    const [url, init] = fn.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/tabs");
    const headers = init.headers as Record<string, string>;
    expect(headers["X-Tyller-Version"]).toBe("7");
    expect(headers["X-Tyller-Document"]).toBe("doc-1");
    expect(headers["X-Tyller-Session"]).toBe("sess-1");
    expect(JSON.parse(String(init.body))).toEqual({
      action: "close",
      window: "main",
      spaceId: "s1",
      tabId: 21,
    });
  });

  it("409 surfaces as RemoteError and documentQuery includes document+session", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        jsonResponse(409, { code: "stale_revision", message: "stale" }),
      ),
    );
    await expect(
      requestTabAction(
        { action: "new", spaceId: "s1", mode: "terminal" },
        1,
        "doc",
        "sess",
      ),
    ).rejects.toMatchObject({ status: 409, code: "stale_revision" });
    expect(new RemoteError(409, "x").status).toBe(409);
    expect(documentQuery("abc", "sess")).toBe("?document=abc&session=sess");
    expect(documentQuery("abc")).toBe("?document=abc");
  });

  it("input and resize carry the app session header", async () => {
    const fn = vi.fn(async (_url: string, _init?: RequestInit) =>
      jsonResponse(200, {}),
    );
    vi.stubGlobal("fetch", fn);
    await sendInput(5, Uint8Array.of(65), "doc-1", "sess-1");
    await sendResize(5, { cols: 80, rows: 24 }, "doc-1", "sess-1");
    for (const call of fn.mock.calls) {
      const init = call[1] as RequestInit;
      const headers = init.headers as Record<string, string>;
      expect(headers["X-Tyller-Document"]).toBe("doc-1");
      expect(headers["X-Tyller-Session"]).toBe("sess-1");
    }
  });
});

describe("RemoteApp monitor (groups, grants, selection, stale, revoked)", () => {
  it("groups by spaceId with spaceName and passes input/resize grants to the live terminal", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse(200, {})));
    render(() => <RemoteApp device={device({}, { input: true, tabs: true })} />);
    const source = FakeEventSource.instances[0]!;
    source.emit(
      "tabs",
      JSON.stringify({
        version: 1,
        tabs: [
          remoteTab(21, "shell", "s1", "alpha", 1073741944),
          remoteTab(22, "proxy", "s2", "beta", 1073741999),
        ],
      }),
    );
    flush();
    expect(screen.getAllByText("alpha").length).toBeGreaterThan(0);
    expect(screen.getAllByText("beta").length).toBeGreaterThan(0);
    const term = screen.getByTestId("remote-terminal");
    expect(term.dataset.pty).toBe("1073741944");
    expect(term.dataset.typing).toBe("false");
    expect(term.dataset.resize).toBe("false");
    expect(term.dataset.nonce).toMatch(/^[0-9a-f]{32}$/);

    fireEvent.click(screen.getByRole("button", { name: "Type" }));
    flush();
    expect(screen.getByTestId("remote-terminal").dataset.typing).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Fit" }));
    flush();
    expect(screen.getByTestId("remote-terminal").dataset.resize).toBe("true");

    // Disconnected terminal: no PTY shows a clear message.
    source.emit(
      "tabs",
      JSON.stringify({
        version: 2,
        tabs: [
          remoteTab(21, "shell", "s1", "alpha", null),
          remoteTab(22, "proxy", "s2", "beta", 1073741999),
        ],
      }),
    );
    flush();
    expect(screen.queryByTestId("remote-terminal")).toBeNull();
    expect(
      screen.getByText("This tab has no live terminal yet."),
    ).toBeTruthy();
  });

  it("read-only monitoring keeps working when input grant is false", () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse(200, {})));
    render(() => <RemoteApp device={device({}, { input: false, tabs: true })} />);
    const source = FakeEventSource.instances[0]!;
    source.emit(
      "tabs",
      JSON.stringify({
        version: 1,
        tabs: [remoteTab(21, "shell", "s1", "alpha", 55)],
      }),
    );
    flush();
    expect(screen.getByTestId("remote-terminal").dataset.pty).toBe("55");
    expect(screen.getByTestId("remote-terminal").dataset.typing).toBe("false");
    expect(screen.getByTestId("remote-terminal").dataset.resize).toBe("false");
    expect(screen.queryByRole("button", { name: "Type" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Fit" })).toBeNull();
  });

  it("new tab uses last snapshot version, returns tabId, and selects it when delivered", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url === "/api/tabs" && init?.method === "POST") {
        return jsonResponse(200, { ok: true, tabId: 21 });
      }
      return jsonResponse(200, {});
    });
    vi.stubGlobal("fetch", fetchMock);
    render(() => <RemoteApp device={device()} />);
    const source = FakeEventSource.instances[0]!;
    source.emit(
      "tabs",
      JSON.stringify({
        version: 4,
        tabs: [remoteTab(1, "one", "s1", "alpha", 11)],
      }),
    );
    flush();
    fireEvent.click(
      screen.getByRole("button", { name: "New terminal in alpha" }),
    );
    await vi.waitFor(() =>
      expect(fetchMock).toHaveBeenCalledTimes(1),
    );
    const call = fetchMock.mock.calls[0] as unknown as [
      string,
      RequestInit,
    ];
    expect(call[0]).toBe("/api/tabs");
    const init = call[1];
    const headers = init.headers as Record<string, string>;
    expect(headers["X-Tyller-Version"]).toBe("4");
    expect(headers["X-Tyller-Document"]).toMatch(/^[0-9a-f]{32}$/);
    expect(JSON.parse(String(init.body))).toEqual({
      action: "new",
      spaceId: "s1",
      mode: "terminal",
    });

    source.emit(
      "tabs",
      JSON.stringify({
        version: 5,
        tabs: [
          remoteTab(1, "one", "s1", "alpha", 11),
          remoteTab(21, "created", "s1", "alpha", 121),
        ],
      }),
    );
    flush();
    await vi.waitFor(() =>
      expect(screen.getByTestId("remote-terminal").dataset.pty).toBe("121"),
    );
    expect(screen.getByRole("heading").textContent).toContain("created");
  });

  it("stale version refreshes state once and retries once with the fresh stamp", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    let tabPosts = 0;
    const fetchMock = vi.fn(async (url: string) =>
      url === "/api/tabs" && ++tabPosts === 1
        ? jsonResponse(409, { code: "stale_revision", message: "stale revision" })
        : jsonResponse(200, {}),
    );
    vi.stubGlobal("fetch", fetchMock);
    render(() => <RemoteApp device={device()} />);
    const source = FakeEventSource.instances[0]!;
    source.emit(
      "tabs",
      JSON.stringify({
        version: 1,
        tabs: [remoteTab(1, "one", "s1", "alpha", 11)],
      }),
    );
    flush();
    fireEvent.click(
      screen.getByRole("button", { name: "New terminal in alpha" }),
    );
    // 409 -> refresh opens a fresh feed; deliver a newer stamp on it.
    await vi.waitFor(() => expect(FakeEventSource.instances).toHaveLength(2));
    expect(FakeEventSource.instances[1]!.url).toBe(source.url);
    FakeEventSource.instances[1]!.emit(
      "tabs",
      JSON.stringify({
        version: 2,
        tabs: [remoteTab(1, "one", "s1", "alpha", 11)],
      }),
    );
    flush();
    // The mutation is replayed exactly once, stamped with version 2.
    await vi.waitFor(() => expect(tabPosts).toBe(2));
    const stamps = (
      fetchMock.mock.calls as unknown as Array<[string, RequestInit]>
    )
      .filter(([url]) => url === "/api/tabs")
      .map(([, init]) => init?.headers as Record<string, string>);
    expect(stamps[0]!["X-Tyller-Version"]).toBe("1");
    expect(stamps[1]!["X-Tyller-Version"]).toBe("2");
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(tabPosts).toBe(2);
  });

  it("revocation clears terminals and returns to pairing", async () => {
    vi.stubGlobal("EventSource", FakeEventSource as unknown);
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse(200, {})));
    const onUnauthorized = vi.fn();
    render(() => (
      <RemoteApp device={device()} onUnauthorized={onUnauthorized} />
    ));
    const source = FakeEventSource.instances[0]!;
    source.emit(
      "tabs",
      JSON.stringify({
        version: 1,
        tabs: [remoteTab(1, "one", "s1", "alpha", 11)],
      }),
    );
    flush();
    expect(screen.getByTestId("remote-terminal")).toBeTruthy();
    source.emit("access", JSON.stringify({ code: "unauthenticated" }));
    await vi.waitFor(() => expect(onUnauthorized).toHaveBeenCalledOnce());
    flush();
    expect(screen.queryByTestId("remote-terminal")).toBeNull();
  });
});

describe("remote readiness and app separation guards", () => {
  it("awaits the delayed runtime ready promise and resolves session+grant+nonce", async () => {
    let release!: (value: unknown) => void;
    const ready = new Promise((resolve) => {
      release = resolve;
    });
    (globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__ = true;
    (
      globalThis as { __TYLLER_REMOTE_READY__?: Promise<unknown> }
    ).__TYLLER_REMOTE_READY__ = ready;
    let resolved = false;
    const pending = resolveRemoteWorkspace().then((ctx) => {
      resolved = true;
      return ctx;
    });
    await Promise.resolve();
    expect(resolved).toBe(false);
    release({
      id: "sess-1",
      label: "remote-0",
      tab: "t1",
      grantEpoch: "18446744073709551615",
      grant: { app: true, input: true, tabs: true },
      documentNonce: "f".repeat(32),
    });
    const ctx = await pending;
    expect(ctx?.session.id).toBe("sess-1");
    expect(ctx?.session.grantEpoch).toBe("18446744073709551615");
    expect(ctx?.grant).toEqual({ app: true, input: true, tabs: true });
    expect(ctx?.documentNonce).toBe("f".repeat(32));
    expect(resolveRemoteContext({ id: "s1", documentNonce: "bad" })).toBeNull();
    expect((globalThis as { isTauri?: unknown }).isTauri).toBeUndefined();
  });

  it("keeps native boot/reconcile behind native = isTauri() && !remote", () => {
    const appMain = read("web/src/app/main.tsx");
    expect(appMain).toContain("resolveRemoteWorkspace()");
    expect(appMain).toContain("const native = isTauri() && !remote;");
    expect(appMain.indexOf("if (native)")).toBeGreaterThan(-1);
    expect(appMain.indexOf("commands.workspaceBoot()")).toBeGreaterThan(
      appMain.indexOf("if (native)"),
    );
    expect(appMain.indexOf("ptyReconcile()")).toBeGreaterThan(
      appMain.indexOf("if (native)"),
    );
    const runtimeMain = read("web/src/web/runtime/main.ts");
    expect(runtimeMain).toContain("newDocumentNonce()");
    expect(runtimeMain).toContain("grantEpoch: currentSession.grantEpoch");
    expect(runtimeMain).toContain('"X-Tyller-Document": documentNonce');
    expect(runtimeMain).not.toContain("isTauri");
    const app = [
      "App.tsx",
      "AppClosePrompts.tsx",
      "AppOverlays.tsx",
      "AppPanes.tsx",
      "AppStatusBar.tsx",
      "AppViews.tsx",
      "appAgentActions.ts",
      "appAgents.ts",
      "appBase.ts",
      "appCards.ts",
      "appFiles.ts",
      "appFolders.ts",
      "appParts.ts",
      "appPlaces.ts",
      "appShortcuts.ts",
      "appState.ts",
      "appTabs.ts",
      "appWorkers.ts",
    ]
      .map((file) => read(`web/src/app/${file}`))
      .join("\n");
    expect(app).toContain("const workspaceAvailable = native || remote;");
    expect(app).toContain("if (remote) return RemoteTerminalSurface;");
    expect(app).toContain("scopedTabs.snapshot()?.version ?? null");
    expect(app).not.toContain("globalThis.isTauri");
  });
});

describe("explorer reuse in remote mode (duplicate roots stay distinct)", () => {
  it("opens a root per space with defaults false and resets on space change", async () => {
    coreMocks.explorerOpen.mockClear();
    coreMocks.explorerSetPreferences.mockClear();
    const [spaceId, setSpaceId] = createSignal("space-a");
    const errors: unknown[] = [];
    const view = createRoot((dispose) => {
      const explorer = useExplorer(
        {
          rootPath: "/home/ada/code",
          get spaceId() {
            return spaceId();
          },
          workspace: { kind: "local" },
          get preferences() {
            return { showHidden: false, gitDecorations: false };
          },
        },
        (error) => errors.push(error),
      );
      return { explorer, dispose };
    });
    await vi.waitFor(() =>
      expect(coreMocks.explorerOpen).toHaveBeenCalledTimes(1),
    );
    expect(coreMocks.explorerOpen).toHaveBeenCalledWith(
      "space-a",
      "/home/ada/code",
      { kind: "local" },
      { showHidden: false, gitDecorations: false },
      "tok-1",
    );
    // Same root in a different space opens its own explorer root.
    setSpaceId("space-b");
    await vi.waitFor(() =>
      expect(coreMocks.explorerOpen).toHaveBeenCalledTimes(2),
    );
    expect(coreMocks.explorerOpen).toHaveBeenLastCalledWith(
      "space-b",
      "/home/ada/code",
      { kind: "local" },
      { showHidden: false, gitDecorations: false },
      "tok-1",
    );
    expect(errors).toEqual([]);
    view.dispose();
  });
});

describe("stage 4b QA fixes (B5)", () => {
  it("Retry success resolves the deferred ready promise so /app/ mounts without reload", () => {
    const runtime = read("web/src/web/runtime/main.ts");
    // Ready promise is deferred, not resolved with the empty state on 403.
    expect(runtime).toContain("let resolveReady");
    expect(runtime).toContain("new Promise((resolve) =>");
    // Retry clears the unassigned flag and releases the pending mount.
    expect(runtime).toContain("__TYLLER_UNASSIGNED__ = false");
    expect(runtime).toContain("resolveReady?.(readyState())");
    // No reload on the Retry path (block ends at the notice helper).
    const retryStart = runtime.indexOf("__TYLLER_UNASSIGNED__ = false");
    const retryEnd = runtime.indexOf("class UnassignedError", retryStart);
    expect(runtime.slice(retryStart, retryEnd)).not.toContain("location.reload()");
    const appMain = read("web/src/app/main.tsx");
    expect(appMain).toContain("await window.__TYLLER_REMOTE_READY__;");
  });

  it("TypingBar quick keys are one scrolling row on the monitor and in /app/", () => {
    const row = (keysOnly: boolean) => {
      const root = document.createElement("div");
      const dispose = mount(
        () => (
          <TypingBar
            keysOnly={keysOnly}
            mods={NO_MODS}
            onMods={() => {}}
            onKey={() => {}}
            onChar={() => {}}
            onText={() => {}}
            onInterrupt={() => {}}
          />
        ),
        root,
      );
      const bar = root.querySelector('[role="toolbar"]') as HTMLElement;
      const found = {
        bar: bar.className,
        keys: [...bar.querySelectorAll("button")].slice(0, 14).map((b) => b.outerHTML),
        composer: root.querySelector("textarea") !== null,
      };
      dispose();
      return found;
    };
    const monitor = row(false);
    const app = row(true);
    expect(monitor.bar).toContain("overflow-x-auto");
    expect(monitor.bar).not.toContain("flex-wrap");
    expect(monitor.bar).toBe(app.bar);
    expect(monitor.keys).toEqual(app.keys);
    expect([monitor.composer, app.composer]).toEqual([true, false]);
  });
});

describe("stage 4 QA fixes (B4)", () => {
  it("toast container is click-through while the toast card stays interactive", () => {
    const css = read("web/src/ui/sonner.css");
    expect(css).toMatch(/\.tyller-toaster \{[^}]*pointer-events: none/);
    expect(css).toMatch(/\.tyller-toast \{[^}]*pointer-events: auto/);
  });

  it("SpaceList reorders spaces remotely and keeps tab drag native-only", () => {
    const src = ["SpaceList.tsx", "SpaceListRows.tsx", "spaceListState.ts"]
      .map((file) => read(`web/src/features/spaces/${file}`))
      .join("\n");
    expect(src).toContain('kind: "reorderSpaces"');
    expect(src).not.toContain("remote ? activate?.() : undefined");
  });

  it("TabBar remote activation goes through onFocusTab; pending new tab selects on delivery", () => {
    const tabBar = read("web/src/features/tabs/TabBar.tsx");
    expect(tabBar).toContain("onFocusTab?: (tabId: number) => void;");
    expect(tabBar).toContain('aria-selected={active() ? "true" : "false"}');
    const tabs = read("web/src/web/remoteTabActions.ts");
    expect(tabs).toContain("focusTab(tabId: number)");
    const app = read("web/src/app/AppViews.tsx");
    expect(app).toContain("remoteTabs?.focusTab(tabId)");
  });

  it("/app/ unassigned is a clean single notice + Retry that mints a fresh nonce, no console.error", () => {
    const runtime = read("web/src/web/runtime/main.ts");
    expect(runtime).toContain("__TYLLER_UNASSIGNED__");
    expect(runtime).toContain("No Spaces assigned. Ask a full-access device or the Tyller window for access.");
    expect(runtime).toContain("documentNonce = newDocumentNonce()");
    expect(runtime).toContain("!(err instanceof UnassignedError)");
    const appMain = read("web/src/app/main.tsx");
    expect(appMain.indexOf("__TYLLER_UNASSIGNED__")).toBeGreaterThan(-1);
    expect(appMain.indexOf("__TYLLER_UNASSIGNED__")).toBeLessThan(
      appMain.indexOf("resolveRemoteWorkspace()"),
    );
  });

  it("resource popout uses the host probes in /app/ like React", () => {
    const pill = read("web/src/features/statusbar/ResourceUsagePill.tsx");
    expect(pill).toContain("commands.sysResourceUsage()");
    expect(pill).toContain("sysFolderSize(path)");
  });

  it("Monitor renders the unassigned message exactly once with one Retry", () => {
    const src = read("web/src/web/RemoteApp.tsx");
    expect(src.match(/UNASSIGNED_MESSAGE/g)?.length).toBe(2); // export + single render
    for (const file of ["RemoteApp.tsx", "MonitorTabList.tsx", "monitorTabs.ts"]) {
      expect(read(`web/src/web/${file}`)).not.toContain("Access denied: this device has no authorized spaces");
    }
    expect(src.match(/>Retry</g)?.length ?? src.match(/Retry/g)?.length).toBeLessThanOrEqual(2);
  });
});
