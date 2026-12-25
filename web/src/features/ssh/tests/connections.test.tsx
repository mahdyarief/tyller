import { render } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  remoteConnect: vi.fn(async () => null),
  remoteState: vi.fn(async () => []),
  workspaceAuthorize: vi.fn(async (path: string) => path),
}));
vi.mock("@/core/commands", () => ({ commands: native }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

import { applySnapshot, ensureConnected, sshReadyEpochs } from "../connections";
import { RemoteGate } from "../RemoteGate";

beforeEach(() => vi.clearAllMocks());

describe("ensureConnected", () => {
  it("resolves when the host becomes ready, also before Solid flushes", async () => {
    const done = ensureConnected("ok");
    applySnapshot({ host: "ok", state: { state: "connecting" } });
    applySnapshot({ host: "ok", state: { state: "ready" } });
    await expect(done).resolves.toBeUndefined();
  });
  it("rejects with this attempt's reason, not an earlier one or another host's", async () => {
    applySnapshot({ host: "bad", state: { state: "failed", reason: "old" } });
    const done = ensureConnected("bad");
    applySnapshot({ host: "bad", state: { state: "failed", reason: "old" } });
    applySnapshot({ host: "bad", state: { state: "connecting" } });
    applySnapshot({ host: "else", state: { state: "failed", reason: "other" } });
    applySnapshot({ host: "bad", state: { state: "failed", reason: "no such host" } });
    await expect(done).rejects.toThrow("no such host");
  });
});

describe("RemoteGate", () => {
  it("shows the state until the server is ready, and remounts on each connection", async () => {
    let mounts = 0;
    const Tree = () => {
      mounts++;
      return <div>files</div>;
    };
    const { container, getByText, queryByText } = render(() => (
      <RemoteGate host="box" root="/srv">
        <Tree />
      </RemoteGate>
    ));
    expect(container.textContent).toContain("Not connected");
    expect(getByText("Connect")).toBeTruthy();
    applySnapshot({ host: "box", state: { state: "failed", reason: "refused" } });
    flush();
    expect(container.textContent).toContain("refused");
    expect(mounts).toBe(0);
    applySnapshot({ host: "box", state: { state: "ready" } });
    await vi.waitFor(() => expect(getByText("files")).toBeTruthy());
    expect(native.workspaceAuthorize).toHaveBeenCalledWith("/srv", { kind: "ssh", host: "box" });
    applySnapshot({ host: "box", state: { state: "reconnecting", retry: 1, reason: "lost" } });
    flush();
    expect(queryByText("files")).toBeNull();
    applySnapshot({ host: "box", state: { state: "ready" } });
    await vi.waitFor(() => expect(getByText("files")).toBeTruthy());
    expect(mounts).toBe(2);
    expect(sshReadyEpochs().box).toBe(2);
  });
});
