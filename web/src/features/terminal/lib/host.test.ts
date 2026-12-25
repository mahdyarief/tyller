import { commands } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  type HostRowState,
  type HostStatus,
  hostDetached,
  hostReattachDetached,
  hostRowText,
  hostStopAllDetached,
  hostStopDetached,
} from "./host";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke,
}));

afterEach(() => {
  invoke.mockReset();
});

const shell = {
  id: 7,
  cwd: "/work",
  title: "claude",
  agent: "claude",
  startedMs: 1_700_000_000_000,
  activity: "running" as const,
  instance: "host-a",
};

const full = { input: true, tabs: true, app: true };
const limited = { input: true, tabs: false, app: true };

function browser(grant: typeof full) {
  return {
    session: { id: "browser", label: "remote" },
    grant,
    documentNonce: "a".repeat(32),
  };
}

describe("hostRowText", () => {
  it("shows running shells when the host is running", () => {
    const status: HostStatus = {
      enabled: true,
      running: true,
      version: "1.2.3",
      instance: null,
      shells: 2,
      reason: null,
    };
    const state: HostRowState = { kind: "ok", status };
    expect(hostRowText(state)).toBe("2 running · v1.2.3");
  });

  it("shows the reason when the host is stopped", () => {
    const status: HostStatus = {
      enabled: true,
      running: false,
      version: null,
      instance: null,
      shells: 0,
      reason: "host not started",
    };
    const state: HostRowState = { kind: "ok", status };
    expect(hostRowText(state)).toBe("host not started");
  });

  it("shows 'not running' when no reason is given", () => {
    const status: HostStatus = {
      enabled: false,
      running: false,
      version: null,
      instance: null,
      shells: 0,
      reason: null,
    };
    const state: HostRowState = { kind: "ok", status };
    expect(hostRowText(state)).toBe("not running");
  });

  it("shows the error message when reading status fails", () => {
    const state: HostRowState = { kind: "error", message: "boom" };
    expect(hostRowText(state)).toBe("couldn't read status: boom");
  });

  it("shows nothing while loading", () => {
    const state: HostRowState = { kind: "loading" };
    expect(hostRowText(state)).toBe("");
  });
});

it("lists detached shells in a full-access browser and keeps the list empty otherwise", async () => {
  const list = vi.spyOn(commands, "hostDetached").mockResolvedValue([shell]);
  try {
    setRemoteContext(browser(full));
    await expect(hostDetached()).resolves.toEqual([shell]);
    expect(list).toHaveBeenCalledOnce();
    setRemoteContext(browser(limited));
    await expect(hostDetached()).resolves.toEqual([]);
    expect(list).toHaveBeenCalledOnce();
    setRemoteContext(null);
    await hostDetached();
    expect(list).toHaveBeenCalledTimes(2);
  } finally {
    setRemoteContext(null);
    list.mockRestore();
  }
});

it("lists, stops and reattaches a detached terminal in a full-access browser with the active Space", async () => {
  const list = vi.spyOn(commands, "hostDetached").mockResolvedValue([shell]);
  const stop = vi.spyOn(commands, "hostStopDetached").mockResolvedValue(true);
  const stopAll = vi
    .spyOn(commands, "hostStopAllDetached")
    .mockResolvedValue(1);
  invoke.mockResolvedValue(55);
  try {
    setRemoteContext(browser(full));
    await expect(hostDetached()).resolves.toEqual([shell]);
    await expect(hostStopDetached(shell)).resolves.toBe(true);
    await expect(hostStopAllDetached([shell])).resolves.toBe(1);
    await expect(
      hostReattachDetached({ ...shell, id: 80 }, "space-a"),
    ).resolves.toBe(55);
    expect(list).toHaveBeenCalledOnce();
    expect(stop).toHaveBeenCalledWith(
      shell.id,
      shell.startedMs,
      shell.instance,
    );
    expect(stopAll).toHaveBeenCalledWith([
      { id: shell.id, startedMs: shell.startedMs, instance: shell.instance },
    ]);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("host_reattach_detached", {
      id: 80,
      startedMs: shell.startedMs,
      instance: shell.instance,
      spaceId: "space-a",
    });
  } finally {
    setRemoteContext(null);
    list.mockRestore();
    stop.mockRestore();
    stopAll.mockRestore();
  }
});

it("sends no detached terminal command from a limited browser", async () => {
  const list = vi.spyOn(commands, "hostDetached").mockResolvedValue([shell]);
  const stop = vi.spyOn(commands, "hostStopDetached").mockResolvedValue(true);
  const stopAll = vi
    .spyOn(commands, "hostStopAllDetached")
    .mockResolvedValue(1);
  try {
    setRemoteContext(browser(limited));
    await expect(hostDetached()).resolves.toEqual([]);
    await expect(hostStopDetached(shell)).rejects.toThrow(/full access/i);
    await expect(hostStopAllDetached([shell])).rejects.toThrow(/full access/i);
    await expect(
      hostReattachDetached({ ...shell, id: 81 }, "space-a"),
    ).rejects.toThrow(/full access/i);
    expect(list).not.toHaveBeenCalled();
    expect(stop).not.toHaveBeenCalled();
    expect(stopAll).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  } finally {
    setRemoteContext(null);
    list.mockRestore();
    stop.mockRestore();
    stopAll.mockRestore();
  }
});

describe("hostReattachDetached", () => {
  it("rejects shells already reattached or in flight without calling the host twice", async () => {
    const reattach = vi
      .spyOn(commands, "hostReattachDetached")
      .mockResolvedValue(42);
    try {
      const first = hostReattachDetached({ ...shell, id: 71 });
      const second = hostReattachDetached({ ...shell, id: 71 });
      await expect(first).resolves.toBe(42);
      await expect(second).resolves.toBe(42);
      await expect(hostReattachDetached({ ...shell, id: 71 })).resolves.toBe(
        42,
      );
      expect(reattach).toHaveBeenCalledOnce();
      expect(reattach).toHaveBeenCalledWith(71, shell.startedMs, "host-a");
    } finally {
      reattach.mockRestore();
    }
  });

  it("keeps a failed reattach retryable", async () => {
    const reattach = vi
      .spyOn(commands, "hostReattachDetached")
      .mockRejectedValueOnce(new Error("gone"))
      .mockResolvedValueOnce(9);
    try {
      await expect(hostReattachDetached({ ...shell, id: 72 })).rejects.toThrow(
        "gone",
      );
      await expect(hostReattachDetached({ ...shell, id: 72 })).resolves.toBe(9);
      expect(reattach).toHaveBeenCalledTimes(2);
    } finally {
      reattach.mockRestore();
    }
  });

  it("refuses malformed identities and limited browser sessions before calling the host", async () => {
    const reattach = vi
      .spyOn(commands, "hostReattachDetached")
      .mockResolvedValue(1);
    try {
      await expect(
        hostReattachDetached({ ...shell, id: 73, instance: "" }),
      ).rejects.toThrow("invalid detached shell identity");
      await expect(
        hostReattachDetached({ ...shell, id: 73, startedMs: -1 }),
      ).rejects.toThrow("invalid detached shell identity");
      setRemoteContext({
        session: { id: "browser", label: "remote" },
        grant: { input: true, tabs: false, app: true },
        documentNonce: "b".repeat(32),
      });
      await expect(
        hostReattachDetached({ ...shell, id: 74 }, "space-a"),
      ).rejects.toThrow(/full access/i);
      expect(reattach).not.toHaveBeenCalled();
      expect(invoke).not.toHaveBeenCalled();
    } finally {
      setRemoteContext(null);
      reattach.mockRestore();
    }
  });
});
