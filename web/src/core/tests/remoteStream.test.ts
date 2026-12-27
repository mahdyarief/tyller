import { createStateClient } from "@/core/state";
import { nativeStateTransport, selectStateTransport } from "@/core/stream";
import { remoteStateTransport } from "@/core/remoteStream";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { resolveRemoteContext } from "@/core/remoteResolve";
import { createRoot, flush, snapshot } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";

const core = vi.hoisted(() => ({
  invoke: vi.fn(),
  convertFileSrc: vi.fn((path: string) => `asset://${path}`),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: core.invoke,
  convertFileSrc: core.convertFileSrc,
}));

vi.mock("@/core/bindings", () => ({
  commands: {
    stateStreamOpen: vi.fn(),
    stateSubscribe: vi.fn(),
    stateUnsubscribe: vi.fn(),
  },
}));

const NONCE_A = "a".repeat(32);
const NONCE_B = "b".repeat(32);

function context(id: string, nonce: string) {
  return resolveRemoteContext({
    id,
    label: `remote-${id}`,
    tab: "tab-1",
    grant: { input: true, tabs: true, app: true },
    documentNonce: nonce,
  });
}

type Pending = {
  cmd: string;
  args: Record<string, unknown>;
  resolve: (value: unknown) => void;
  reject: (error: unknown) => void;
};

function harness() {
  const pending: Pending[] = [];
  const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
  let openCount = 0;
  core.invoke.mockImplementation(
    (cmd: string, args: Record<string, unknown> = {}) => {
      calls.push({ cmd, args });
      if (cmd === "state_stream_open") {
        openCount += 1;
        return Promise.resolve(`token-${openCount}`);
      }
      if (cmd === "state_subscribe" || cmd === "state_unsubscribe") {
        return Promise.resolve(null);
      }
      if (cmd === "state_poll") {
        return new Promise((resolve, reject) => {
          pending.push({ cmd, args, resolve, reject });
        });
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    },
  );
  const { useTopic, useStateStreamToken } =
    createStateClient(selectStateTransport);
  return {
    calls,
    pending,
    useTopic,
    useStateStreamToken,
    polls: () => calls.filter((c) => c.cmd === "state_poll"),
    subscribes: () => calls.filter((c) => c.cmd === "state_subscribe"),
    unsubscribes: () => calls.filter((c) => c.cmd === "state_unsubscribe"),
    opens: () => calls.filter((c) => c.cmd === "state_stream_open"),
  };
}

afterEach(() => {
  setRemoteContext(null);
  core.invoke.mockReset();
  core.convertFileSrc.mockClear();
  flush();
});

describe("remote state transport (POST /api/app/invoke table)", () => {
  it("selects the remote transport lazily and decodes snapshot + delta polls", async () => {
    // No remote context yet: native transport is selected.
    expect(selectStateTransport()).toBe(nativeStateTransport);
    setRemoteContext(context("s1", NONCE_A));
    await vi.waitFor(() => expect(selectStateTransport()).toBe(remoteStateTransport));

    const h = harness();
    const view = createRoot((dispose) => ({
      store: h.useTopic("workspace"),
      token: h.useStateStreamToken(),
      dispose,
    }));
    await vi.waitFor(() => expect(h.polls()).toHaveLength(1));
    expect(h.opens()).toHaveLength(1);
    expect(h.opens()[0]!.args).toEqual({});
    expect(h.subscribes()[0]!.args).toEqual({
      topic: "workspace",
      token: "token-1",
    });
    expect(h.polls()[0]!.args).toEqual({ token: "token-1", since: 0 });
    await vi.waitFor(() => expect(view.token()).toBe("token-1"));

    h.pending[0]!.resolve({
      rev: 1,
      snapshot: true,
      frames: [
        {
          topic: "workspace",
          rev: 1,
          kind: "replace",
          data: { activeId: "default", spaces: [] },
        },
      ],
    });
    await vi.waitFor(() => expect(h.polls()).toHaveLength(2));
    flush();
    expect(snapshot(view.store)).toEqual({
      value: { activeId: "default", spaces: [] },
    });
    expect(h.polls()[1]!.args).toEqual({ token: "token-1", since: 1 });

    h.pending[1]!.resolve({
      rev: 2,
      snapshot: false,
      frames: [
        {
          topic: "workspace",
          rev: 2,
          kind: "replace",
          data: { activeId: "other", spaces: [] },
        },
      ],
    });
    await vi.waitFor(() =>
      expect(snapshot(view.store)).toEqual({
        value: { activeId: "other", spaces: [] },
      }),
    );
    view.dispose();
    await vi.waitFor(() => expect(h.unsubscribes()[0]?.args).toEqual({
      topic: "workspace",
      token: "token-1",
    }));
  });

  it("maps stream_expired to a reopened token and invalid_topic to no retry", async () => {
    setRemoteContext(context("s1", NONCE_A));
    const h = harness();
    core.invoke.mockImplementation(
      (cmd: string, args: Record<string, unknown> = {}) => {
        h.calls.push({ cmd, args });
        if (cmd === "state_stream_open") {
          return Promise.resolve(`token-${h.opens().length}`);
        }
        if (cmd === "state_subscribe") {
          if (args.topic === "bad") {
            return Promise.reject({ code: "invalid_topic", message: "bad" });
          }
          return Promise.resolve(null);
        }
        if (cmd === "state_unsubscribe") return Promise.resolve(null);
        if (cmd === "state_poll") {
          return new Promise((resolve, reject) => {
            h.pending.push({ cmd, args, resolve, reject });
          });
        }
        return Promise.reject(new Error(cmd));
      },
    );

    const bad = createRoot((dispose) => ({
      store: h.useTopic("bad"),
      dispose,
    }));
    const good = createRoot((dispose) => ({
      store: h.useTopic("workspace"),
      dispose,
    }));
    await vi.waitFor(() => expect(h.polls()).toHaveLength(1));
    // The invalid topic is never subscribed twice and never polled.
    expect(
      h.subscribes().filter((c) => c.args.topic === "bad"),
    ).toHaveLength(1);
    expect(h.polls()[0]!.args).toEqual({
      token: "token-1",
      since: 0,
    });

    // Expire the stream: the poll rejects with stream_expired, which must
    // reopen a fresh token and resubscribe the healthy topic.
    h.pending[0]!.reject({ code: "stream_expired", message: "expired" });
    await vi.waitFor(() => expect(h.opens().length).toBeGreaterThanOrEqual(2));
    await vi.waitFor(() =>
      expect(
        h.subscribes().some((c) => c.args.token !== "token-1"),
      ).toBe(true),
    );
    const last = h.subscribes().at(-1)!;
    expect(last.args.topic).toBe("workspace");
    await vi.waitFor(() =>
      expect(h.polls().at(-1)!.args).toEqual({
        token: last.args.token,
        since: 0,
      }),
    );
    bad.dispose();
    good.dispose();
  });

  it.each(["workers:a", "chat:a", "space:b"])("keeps the other topics when %s is refused", async (topic) => {
    setRemoteContext(context("s1", NONCE_A));
    const h = harness();
    const normal = core.invoke.getMockImplementation()!;
    core.invoke.mockImplementation((cmd, args) => {
      if (cmd !== "state_subscribe" || args.topic !== topic)
        return normal(cmd, args);
      h.calls.push({ cmd, args });
      return Promise.reject({ code: "not_found", message: "not granted" });
    });
    const page = createRoot((dispose) => ({
      store: h.useTopic("workspace"),
      dispose,
    }));
    await vi.waitFor(() => expect(h.polls()).toHaveLength(1));
    h.pending[0]!.resolve({
      rev: 1,
      snapshot: true,
      frames: [
        { topic: "workspace", rev: 1, kind: "replace", data: { activeId: "a" } },
      ],
    });
    await vi.waitFor(() => expect(h.polls()).toHaveLength(2));
    const panel = createRoot((dispose) => ({
      store: h.useTopic(topic),
      dispose,
    }));
    const refused = () =>
      h.subscribes().filter((c) => c.args.topic === topic);
    await vi.waitFor(() => expect(refused()).toHaveLength(1));
    // Longer than the retry delay of the stream.
    await new Promise((resolve) => setTimeout(resolve, 650));
    flush();
    expect(refused()).toHaveLength(1);
    expect(h.opens()).toHaveLength(1);
    expect(page.store.value).toEqual({ activeId: "a" });
    expect(panel.store.value).toBeUndefined();
    panel.dispose();
    page.dispose();
  });

  it("still ends the page when the space it shows is refused", async () => {
    const topic = "space:a";
    setRemoteContext(context("s1", NONCE_A));
    const h = harness();
    const normal = core.invoke.getMockImplementation()!;
    core.invoke.mockImplementation((cmd, args) => {
      if (cmd !== "state_subscribe" || args.topic !== topic)
        return normal(cmd, args);
      h.calls.push({ cmd, args });
      return Promise.reject({ code: "not_found", message: "not granted" });
    });
    const page = createRoot((dispose) => ({
      store: h.useTopic("workspace"),
      dispose,
    }));
    await vi.waitFor(() => expect(h.polls()).toHaveLength(1));
    h.pending[0]!.resolve({
      rev: 1,
      snapshot: true,
      frames: [
        { topic: "workspace", rev: 1, kind: "replace", data: { activeId: "a" } },
      ],
    });
    await vi.waitFor(() => expect(h.polls()).toHaveLength(2));
    const panel = createRoot((dispose) => ({
      store: h.useTopic(topic),
      dispose,
    }));
    const refused = () =>
      h.subscribes().filter((c) => c.args.topic === topic);
    await vi.waitFor(() => expect(refused()).toHaveLength(1));
    await vi.waitFor(() => {
      flush();
      expect(page.store.value).toBeUndefined();
    });
    panel.dispose();
    page.dispose();
  });

  it("clears stores and stops retrying on permanent denial, then resumes on a fresh epoch", async () => {
    setRemoteContext(context("s1", NONCE_A));
    const h = harness();
    const view = createRoot((dispose) => ({
      store: h.useTopic("workspace"),
      token: h.useStateStreamToken(),
      dispose,
    }));
    await vi.waitFor(() => expect(h.polls()).toHaveLength(1));
    h.pending[0]!.resolve({
      rev: 1,
      snapshot: true,
      frames: [
        { topic: "workspace", rev: 1, kind: "replace", data: { activeId: "a" } },
      ],
    });
    await vi.waitFor(() => expect(h.polls()).toHaveLength(2));
    flush();
    expect(view.store.value).toEqual({ activeId: "a" });

    h.pending[1]!.reject({ code: "unassigned", message: "No spaces assigned" });
    await vi.waitFor(() => expect(view.store.value).toBeUndefined());
    const opensAfterDenial = h.opens().length;
    const pollsAfterDenial = h.polls().length;
    await new Promise((resolve) => setTimeout(resolve, 650));
    flush();
    expect(h.opens().length).toBe(opensAfterDenial);
    expect(h.polls().length).toBe(pollsAfterDenial);

    // Explicit retry after an epoch change uses the fresh nonce/session.
    setRemoteContext(context("s2", NONCE_B));
    await vi.waitFor(() => expect(h.opens().length).toBe(opensAfterDenial + 1));
    await vi.waitFor(() =>
      expect(h.polls().length).toBeGreaterThan(pollsAfterDenial),
    );
    expect(h.subscribes().at(-1)!.args.token).toBe(`token-${opensAfterDenial + 1}`);
    view.dispose();
  });

  it("ignores late responses from a previous session/epoch", async () => {
    setRemoteContext(context("s1", NONCE_A));
    const h = harness();
    const view = createRoot((dispose) => ({
      store: h.useTopic("workspace"),
      dispose,
    }));
    await vi.waitFor(() => expect(h.polls()).toHaveLength(1));
    const stale = h.pending[0]!;

    // Epoch/session change while the first poll is still in flight: the new
    // token opens and subscribes immediately, and the late old response is
    // ignored once it arrives.
    setRemoteContext(context("s2", NONCE_B));
    await vi.waitFor(() => expect(h.opens()).toHaveLength(2));
    stale.resolve({
      rev: 1,
      snapshot: true,
      frames: [
        {
          topic: "workspace",
          rev: 1,
          kind: "replace",
          data: { activeId: "stale" },
        },
      ],
    });
    await vi.waitFor(() => expect(h.polls()).toHaveLength(2));
    const fresh = h.pending[1]!;
    expect(fresh.args.token).not.toBe(stale.args.token);
    expect(fresh.args.since).toBe(0);
    flush();
    expect(view.store.value).toBeUndefined();

    fresh.resolve({
      rev: 1,
      snapshot: true,
      frames: [
        {
          topic: "workspace",
          rev: 1,
          kind: "replace",
          data: { activeId: "fresh" },
        },
      ],
    });
    await vi.waitFor(() =>
      expect(view.store.value).toEqual({ activeId: "fresh" }),
    );
    view.dispose();
  });

  it("keeps the native path when no remote context is present", async () => {
    // No context: selecting a transport returns the native one and the remote
    // invoke table is never called.
    expect(selectStateTransport()).toBe(nativeStateTransport);
    expect(core.invoke).not.toHaveBeenCalled();
  });
});
