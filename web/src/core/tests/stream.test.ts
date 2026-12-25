import { createStateClient } from "@/core/state";
import { selectStateTransport } from "@/core/stream";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { resolveRemoteContext } from "@/core/remoteResolve";
import { createRoot, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";

const core = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: core.invoke,
  convertFileSrc: vi.fn((path: string) => `asset://${path}`),
}));

vi.mock("@/core/bindings", () => ({
  commands: {
    stateStreamOpen: vi.fn(),
    stateSubscribe: vi.fn(),
    stateUnsubscribe: vi.fn(),
  },
}));

const NONCE = "c".repeat(32);

function context(id: string) {
  return resolveRemoteContext({
    id,
    label: `remote-${id}`,
    tab: "tab-1",
    grant: { input: true, tabs: true, app: true },
    documentNonce: NONCE,
  });
}

type Pending = {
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
          pending.push({ args, resolve, reject });
        });
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    },
  );
  const { useTopic } = createStateClient(selectStateTransport);
  return {
    calls,
    pending,
    useTopic,
    subscribes: (topic: string) =>
      calls.filter((c) => c.cmd === "state_subscribe" && c.args.topic === topic),
    opens: () => calls.filter((c) => c.cmd === "state_stream_open"),
  };
}

afterEach(() => {
  setRemoteContext(null);
  core.invoke.mockReset();
  flush();
});

describe("scoped explorer topics", () => {
  it("treats not_found on an explorer topic as invalid without denying the stream", async () => {
    setRemoteContext(context("s1"));
    const h = harness();
    core.invoke.mockImplementation(
      (cmd: string, args: Record<string, unknown> = {}) => {
        h.calls.push({ cmd, args });
        if (cmd === "state_stream_open") return Promise.resolve("token-1");
        if (cmd === "state_subscribe") {
          if (String(args.topic).startsWith("explorer:"))
            return Promise.reject({ code: "not_found", message: "gone" });
          return Promise.resolve(null);
        }
        if (cmd === "state_unsubscribe") return Promise.resolve(null);
        if (cmd === "state_poll") {
          return new Promise((resolve, reject) => {
            h.pending.push({ args, resolve, reject });
          });
        }
        return Promise.reject(new Error(cmd));
      },
    );

    const view = createRoot((dispose) => ({
      workspace: h.useTopic("workspace"),
      explorer: h.useTopic("explorer:7"),
      dispose,
    }));
    await vi.waitFor(() => expect(h.pending).toHaveLength(1));
    h.pending[0]!.resolve({
      rev: 1,
      snapshot: true,
      frames: [
        { topic: "workspace", rev: 1, kind: "replace", data: { activeId: "a" } },
        { topic: "explorer:7", rev: 1, kind: "replace", data: null },
      ],
    });
    await vi.waitFor(() => expect(h.pending).toHaveLength(2));
    flush();
    expect(view.workspace.value).toEqual({ activeId: "a" });

    // The explorer failure is InvalidTopic: no deny, no sink reset, no reopen.
    expect(h.subscribes("explorer:7")).toHaveLength(1);
    await new Promise((resolve) => setTimeout(resolve, 700));
    expect(h.subscribes("explorer:7")).toHaveLength(1);
    expect(h.opens()).toHaveLength(1);
    expect(view.workspace.value).toEqual({ activeId: "a" });
    view.dispose();
  });

  it("keeps space: topics denied on not_found", async () => {
    setRemoteContext(context("s1"));
    const h = harness();
    core.invoke.mockImplementation(
      (cmd: string, args: Record<string, unknown> = {}) => {
        h.calls.push({ cmd, args });
        if (cmd === "state_stream_open") return Promise.resolve("token-1");
        if (cmd === "state_subscribe") {
          if (String(args.topic).startsWith("space:"))
            return Promise.reject({ code: "not_found", message: "gone" });
          return Promise.resolve(null);
        }
        if (cmd === "state_unsubscribe") return Promise.resolve(null);
        if (cmd === "state_poll") {
          return new Promise((resolve, reject) => {
            h.pending.push({ args, resolve, reject });
          });
        }
        return Promise.reject(new Error(cmd));
      },
    );

    const view = createRoot((dispose) => ({
      workspace: h.useTopic("workspace"),
      space: h.useTopic("space:x"),
      dispose,
    }));

    // A space:* not_found is a lost grant: deny clears every sink and keeps
    // the stream from polling.
    await vi.waitFor(() => expect(h.subscribes("space:x")).toHaveLength(1));
    await vi.waitFor(() => expect(view.workspace.value).toBeUndefined());
    expect(view.space.value).toBeUndefined();
    expect(h.pending).toHaveLength(0);
    expect(h.opens()).toHaveLength(1);
    view.dispose();
  });

  it("resubscribes an invalid explorer topic after a release and re-acquire", async () => {
    setRemoteContext(context("s1"));
    const h = harness();
    let fail = true;
    core.invoke.mockImplementation(
      (cmd: string, args: Record<string, unknown> = {}) => {
        h.calls.push({ cmd, args });
        if (cmd === "state_stream_open") return Promise.resolve("token-1");
        if (cmd === "state_subscribe") {
          if (fail && String(args.topic).startsWith("explorer:"))
            return Promise.reject({ code: "not_found", message: "gone" });
          return Promise.resolve(null);
        }
        if (cmd === "state_unsubscribe") return Promise.resolve(null);
        if (cmd === "state_poll") {
          return new Promise((resolve, reject) => {
            h.pending.push({ args, resolve, reject });
          });
        }
        return Promise.reject(new Error(cmd));
      },
    );

    const first = createRoot((dispose) => ({
      explorer: h.useTopic("explorer:7"),
      dispose,
    }));
    await vi.waitFor(() => expect(h.subscribes("explorer:7")).toHaveLength(1));

    // Release and re-acquire in the same tick, before the invalid entry is
    // pruned: the re-acquire must clear invalid and subscribe again.
    fail = false;
    first.dispose();
    const second = createRoot((dispose) => ({
      explorer: h.useTopic("explorer:7"),
      dispose,
    }));
    await vi.waitFor(() => expect(h.subscribes("explorer:7")).toHaveLength(2));
    const last = h.subscribes("explorer:7").at(-1)!;
    expect(last.args.token).toBe("token-1");
    second.dispose();
  });
});
