import { remoteViewers } from "@/core/terminalControl";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  fetchDevice,
  newDocumentNonce,
  normalizeDevice,
  pairDevice,
  requestTabAction,
  sendInput,
  sendResize,
} from "../api";

function mockFetch(status: number, body: unknown = {}) {
  const fn = vi.fn(async () => ({
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
  }) as Response);
  vi.stubGlobal("fetch", fn);
  return fn;
}

afterEach(() => vi.unstubAllGlobals());

describe("normalizeDevice grant matrix", () => {
  it("missing flags are false", () => {
    expect(normalizeDevice({ id: "1", name: "x", grant: {} }).grant).toEqual({
      input: false,
      tabs: false,
      app: false,
    });
    expect(normalizeDevice({ id: "1", name: "x" }).grant).toEqual({
      input: false,
      tabs: false,
      app: false,
    });
  });
  it("keeps explicit trues", () => {
    expect(
      normalizeDevice({ id: "1", name: "x", grant: { input: true, app: true } }).grant,
    ).toEqual({ input: true, tabs: false, app: true });
  });
});

describe("fetchDevice / pairDevice", () => {
  it("401 means unpaired", async () => {
    mockFetch(401);
    expect(await fetchDevice()).toBeNull();
  });
  it("pair posts code and deviceName with remote header", async () => {
    const fn = mockFetch(200, { id: "d1", name: "phone", grant: { input: true } });
    const device = await pairDevice("123456", "phone");
    expect(device.name).toBe("phone");
    const [, init] = fn.mock.calls[0] as unknown as [string, RequestInit];
    expect(JSON.parse(String(init.body))).toEqual({ code: "123456", deviceName: "phone" });
    expect((init.headers as Record<string, string>)["X-Tyller-Remote"]).toBe("1");
  });
});

describe("document nonce", () => {
  it("is 128-bit hex and unique", () => {
    const a = newDocumentNonce();
    const b = newDocumentNonce();
    expect(a).toMatch(/^[0-9a-f]{32}$/);
    expect(b).toMatch(/^[0-9a-f]{32}$/);
    expect(a).not.toBe(b);
  });
});

describe("tab actions bind version and document", () => {
  it("sends X-Tyller-Version and X-Tyller-Document", async () => {
    const fn = mockFetch(200);
    await requestTabAction({ action: "close", window: "main", tabId: 3 }, 42, "abc");
    const [, init] = fn.mock.calls[0] as unknown as [string, RequestInit];
    const headers = init.headers as Record<string, string>;
    expect(headers["X-Tyller-Version"]).toBe("42");
    expect(headers["X-Tyller-Document"]).toBe("abc");
    expect(headers["X-Tyller-Remote"]).toBe("1");
  });
  it("409 surfaces as RemoteError", async () => {
    mockFetch(409, "stale");
    await expect(
      requestTabAction({ action: "close", window: "main", tabId: 3 }, 1),
    ).rejects.toMatchObject({ status: 409 });
  });
});

describe("input FIFO and resize", () => {
  it("splits a paste over 64 KiB and keeps order", async () => {
    const fn = mockFetch(200);
    const big = new Uint8Array(64 * 1024 + 10).fill(65);
    await sendInput(7, big, "doc1");
    expect(fn).toHaveBeenCalledTimes(2);
    const first = fn.mock.calls[0] as unknown as [string, RequestInit];
    expect(first[0]).toBe("/api/pty/7/input");
    expect((first[1].body as Uint8Array).length).toBe(64 * 1024);
    expect((first[1].headers as Record<string, string>)["X-Tyller-Document"]).toBe("doc1");
  });
  it("sends keys typed during a request together, in order", async () => {
    const bodies: string[] = [];
    let release = () => {};
    vi.stubGlobal("fetch", vi.fn(async (_url: string, init: RequestInit) => {
      bodies.push(new TextDecoder().decode(init.body as Uint8Array));
      if (bodies.length === 1) await new Promise<void>((r) => (release = r));
      return { ok: true, status: 200 } as Response;
    }));
    const type = (text: string) => sendInput(8, new TextEncoder().encode(text), "doc1");
    const first = type("a");
    await vi.waitFor(() => expect(bodies).toEqual(["a"]));
    const rest = [type("b"), type("c"), type("d")];
    release();
    await Promise.all([first, ...rest]);
    expect(bodies).toEqual(["a", "bcd"]);
  });
  it("resize carries document header", async () => {
    const fn = mockFetch(200);
    await sendResize(7, { cols: 80, rows: 24 }, "doc2");
    const [, init] = fn.mock.calls[0] as unknown as [string, RequestInit];
    expect((init.headers as Record<string, string>)["X-Tyller-Document"]).toBe("doc2");
  });
});

it.each([true, false])("buffers the first paste and following keys behind one control question (take %s)", async (take) => {
  remoteViewers.add(42);
  const received: string[] = [];
  let mine = false;
  const request = vi.fn(async (_url: string, init: RequestInit) => {
    if (new Headers(init.headers).get("x-tyller-take") === "4") mine = true;
    if (!mine) return new Response("control-required:4", { status: 409 });
    received.push(new TextDecoder().decode(init.body as Uint8Array));
    return new Response();
  });
  vi.stubGlobal("fetch", request);
  const type = (text: string) => sendInput(42, new TextEncoder().encode(text), "page");
  const first = type("paste");
  const dialog = await vi.waitFor(() => {
    const panel = document.querySelector('[role="alertdialog"]');
    expect(panel).toBeTruthy();
    return panel!;
  });
  const rest = [type("a"), type("b"), type("c")];
  expect(request).toHaveBeenCalledTimes(1);
  expect(received).toEqual([]);
  expect(request.mock.calls[0][1].body).toEqual(new Uint8Array());
  dialog.querySelectorAll("button")[take ? 1 : 0].click();
  await Promise.allSettled([first, ...rest]);
  expect(received.join("")).toBe(take ? "pasteabc" : "");
  expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  expect(request).toHaveBeenCalledTimes(take ? 3 : 1);
  remoteViewers.delete(42);
});
