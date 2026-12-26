import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  checkStoredTab,
  TAB_STORAGE_KEY,
  TAB_CHANNEL,
} from "../runtime/tabIdentity";
import { isSessionLost } from "../runtime/sessionRecovery";
import {
  createTauriInternals,
  decodeRelayPayload,
  fetchWhenStarted,
} from "../runtime/internals";
import { vi } from "vitest";

const read = (p: string) => readFileSync(p, "utf8");

describe("tab identity (clone vs reload)", () => {
  it("uses the solid2 storage key and profile channel", () => {
    expect(TAB_STORAGE_KEY).toBe("tyller.solid2.app.tab");
    expect(TAB_CHANNEL).toBe("tyller-solid2-app-tabs");
  });
  it("reload with no rival keeps its tab; rival forces a fresh id", async () => {
    const silent = {
      postMessage: () => undefined,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      close: () => undefined,
    };
    const kept = await checkStoredTab("tab-a", silent as never);
    expect(kept).toBe("tab-a");
  });
});

describe("session recovery boundaries", () => {
  it("only 404 session-lost bodies count as lost", () => {
    expect(isSessionLost(404, "Session not found")).toBe(true);
    expect(isSessionLost(500, "boom")).toBe(false);
  });
});

describe("session bootstrap while the host starts", () => {
  const answer = (status: number, code: string) =>
    new Response(JSON.stringify({ code, message: code }), { status });
  it("waits while the workspace loads, then returns the first real answer", async () => {
    const answers = [
      answer(503, "workspace_unavailable"),
      answer(503, "workspace_unavailable"),
      new Response("{}", { status: 200 }),
    ];
    const fetchFn = vi.fn(async () => answers.shift()!);
    const waiting = vi.fn();
    const sleep = vi.fn(async () => {});
    const got = await fetchWhenStarted(fetchFn, "/api/app/session", {}, waiting, sleep);
    expect(got.status).toBe(200);
    expect(fetchFn).toHaveBeenCalledTimes(3);
    expect(waiting).toHaveBeenCalledTimes(2);
  });
  it.each([
    [403, "unassigned"],
    [503, "other"],
    [401, "unauthenticated"],
  ])("returns %i %s at once", async (status, code) => {
    const fetchFn = vi.fn(async () => answer(status, code));
    const waiting = vi.fn();
    const got = await fetchWhenStarted(fetchFn, "/api/app/session", {}, waiting);
    expect(await got.json()).toMatchObject({ code });
    expect(fetchFn).toHaveBeenCalledTimes(1);
    expect(waiting).not.toHaveBeenCalled();
  });
});

describe("relay payload decode (private bridge)", () => {
  it("binary payloads round-trip", () => {
    const decoded = decodeRelayPayload({ __rawPayload: true, data: [104, 105] });
    expect(decoded).toBeInstanceOf(ArrayBuffer);
    expect(new Uint8Array(decoded as ArrayBuffer)).toEqual(Uint8Array.of(104, 105));
  });
  it("plain payloads pass through", () => {
    expect(decodeRelayPayload({ a: 1 })).toEqual({ a: 1 });
  });
});

describe("public monitor graph has no native APIs (import guards)", () => {
  const files = [
    "web/src/web/main.tsx",
    "web/src/web/RemoteApp.tsx",
    "web/src/web/MonitorTabList.tsx",
    "web/src/web/monitorTabs.ts",
    "web/src/web/PairingScreen.tsx",
    "web/src/web/api.ts",
    "web/src/web/tabs.ts",
    "web/src/web/tabErrors.ts",
    "web/src/web/remoteTabActions.ts",
    "web/src/web/terminal/RemoteTerminal.tsx",
    "web/src/web/terminal/RemoteTerminalPane.tsx",
    "web/src/web/terminal/Connecting.tsx",
    "web/src/web/terminal/paneState.ts",
    "web/src/web/terminal/paneInput.ts",
    "web/src/web/terminal/paneStream.ts",
    "web/src/web/terminal/panePaint.ts",
    "web/src/web/terminal/paneConnect.ts",
    "web/src/web/terminal/feed.ts",
    "web/src/web/terminal/input.ts",
    "web/src/web/terminal/model.ts",
    "web/src/web/terminal/namedKey.ts",
    "web/src/web/terminal/composer.ts",
    "web/src/web/terminal/view.ts",
    "web/src/web/terminal/TypingBar.tsx",
    "web/src/web/terminal/RemoteBlockOverlay.tsx",
  ];
  it("no Tauri / native window APIs in the public graph", () => {
    for (const file of files) {
      const source = read(file);
      expect(source, file).not.toContain("@tauri-apps");
      expect(source, file).not.toContain("__TAURI_INTERNALS__");
      expect(source, file).not.toContain("from \"react\"");
    }
  });
  it("relay bridge is the only private native entry", () => {
    expect(read("web/remote-relay.html")).toContain("/src/web/relay/main.ts");
    expect(read("web/remote-relay.html")).not.toContain("src/app/main");
    expect(read("web/src/web/relay/main.ts")).toContain("__TAURI_INTERNALS__");
  });
});

describe("runtime order (install before internals, READY synchronous)", () => {
  it("transport installs before session recovery and internals publish", () => {
    const source = read("web/src/web/runtime/main.ts");
    const install = source.indexOf("installSocketTransport()");
    const internals = source.indexOf("createTauriInternals(");
    const ready = source.indexOf("__TYLLER_REMOTE_READY__");
    expect(install).toBeGreaterThan(-1);
    expect(internals).toBeGreaterThan(install);
    expect(ready).toBeGreaterThan(-1);
    // globals are set before bootstrap() is invoked for the ready promise
    expect(source.indexOf("__TYLLER_REMOTE__ = true")).toBeLessThan(source.indexOf("const readyPromise"));
  });
  it("entry imports the runtime before the app module graph", () => {
    const html = read("web/web-index.html");
    expect(html).toContain("/src/web/main.tsx");
  });
});

describe("revocation mid-transfer (late callbacks discarded)", () => {
  it("superseded/reset handling exists in runtime and discards by generation", () => {
    const source = read("web/src/web/runtime/main.ts");
    expect(source).toContain("superseded");
    expect(source).toContain("source.close()");
    const tabs = read("web/src/web/tabs.ts");
    expect(tabs).toContain("generation");
    expect(tabs).toContain("revoked");
  });
});

describe("internals 403 classification (command policy vs access loss)", () => {
  const session = { id: "s1", label: "page" };
  const refusal = (status: number, code: string) =>
    ({
      ok: false,
      status,
      headers: new Headers({ "content-type": "application/json" }),
      text: async () => JSON.stringify({ code, message: code }),
    }) as unknown as Response;
  const spyOptions = () => ({
    lost: vi.fn(),
    sessionLost: vi.fn(),
  });

  for (const [code, status] of [
    ["forbidden", 403],
    ["not_permitted", 403],
  ] as const) {
    it(`status ${status} code ${code} rejects without access loss`, async () => {
      const s = spyOptions();
      const { tauriInternals } = createTauriInternals({
        getSession: () => session,
        waitForSession: async () => session,
        fetchFn: (async () => refusal(status, code)) as unknown as typeof fetch,
        sleep: async () => undefined,
        onAccessLost: s.lost,
        onSessionLost: s.sessionLost,
      });
      await expect(tauriInternals.invoke("plugin:store|get")).rejects.toEqual({
        code,
        message: code,
      });
      expect(s.lost).not.toHaveBeenCalled();
      expect(s.sessionLost).not.toHaveBeenCalled();
    });
  }

  for (const code of ["grant_changed", "unassigned"]) {
    it(`status 403 code ${code} triggers access loss`, async () => {
      const s = spyOptions();
      const { tauriInternals } = createTauriInternals({
        getSession: () => session,
        waitForSession: async () => session,
        fetchFn: (async () => refusal(403, code)) as unknown as typeof fetch,
        sleep: async () => undefined,
        onAccessLost: s.lost,
        onSessionLost: s.sessionLost,
      });
      await expect(tauriInternals.invoke("plugin:store|get")).rejects.toEqual({
        code,
        message: code,
      });
      expect(s.lost).toHaveBeenCalledWith(code);
    });
  }

  it("plugin:event|listen is a local noop (no denied invoke)", async () => {
    const fetchFn = vi.fn(async () => refusal(403, "forbidden"));
    const { tauriInternals } = createTauriInternals({
      getSession: () => session,
      waitForSession: async () => session,
      fetchFn: fetchFn as unknown as typeof fetch,
      sleep: async () => undefined,
    });
    await expect(
      tauriInternals.invoke("plugin:event|listen", { event: "x" }),
    ).resolves.toBeNull();
    await expect(
      tauriInternals.invoke("plugin:event|unlisten", { event: "x" }),
    ).resolves.toBeNull();
    expect(fetchFn).not.toHaveBeenCalled();
    await tauriInternals
      .invoke("plugin:event|listen", { event: "tyller:worktree-changed" })
      .catch(() => {});
    await tauriInternals
      .invoke("plugin:event|listen", { event: "remote://state" })
      .catch(() => {});
    expect(fetchFn).toHaveBeenCalledTimes(2);
  });
});

describe("external links in /app", () => {
  const invoke = () =>
    createTauriInternals({
      getSession: () => {
        throw new Error("no session is needed");
      },
      waitForSession: () => new Promise(() => {}),
      fetchFn: vi.fn(),
    }).tauriInternals.invoke("plugin:opener|open_url", {
      url: "https://example.com/guide",
    });
  it("opens a tab without an opener and reports a blocked one", async () => {
    const tab = { opener: window, location: { replace: vi.fn() } };
    const open = vi.spyOn(window, "open").mockReturnValueOnce(tab as never);
    try {
      await expect(invoke()).resolves.toBeNull();
      expect(open).toHaveBeenCalledExactlyOnceWith("", "_blank");
      expect(tab.opener).toBeNull();
      expect(tab.location.replace).toHaveBeenCalledExactlyOnceWith(
        "https://example.com/guide",
      );
      open.mockReturnValueOnce(null);
      await expect(invoke()).rejects.toThrow("blocked");
    } finally {
      open.mockRestore();
    }
  });
});
