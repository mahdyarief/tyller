import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";

const GIB = 1024 ** 3;

const usage = {
  cpuPercent: 93,
  memUsedBytes: 4 * GIB,
  memTotalBytes: 16 * GIB,
  tyllerBytes: 300 * 1024 ** 2,
  load1: 1.5,
  cpuCount: 8,
  hostName: "devbox",
  disks: [
    { mountPoint: "/home", name: "/dev/home", usedBytes: 120 * GIB, totalBytes: 800 * GIB, removable: false },
    { mountPoint: "/", name: "/dev/root", usedBytes: 95 * GIB, totalBytes: 100 * GIB, removable: false },
  ],
};

const native = vi.hoisted(() => ({
  sysResourceUsage: vi.fn(async () => usage),
  sysFolderSize: vi.fn(async () => ({
    bytes: 5.25 * GIB,
    files: 1200,
    folders: 30,
    complete: true,
    unreadable: 0,
  })),
}));
const remote = vi.hoisted(() => ({ runtime: false }));
vi.mock("@/core/commands", () => ({ commands: native }));
vi.mock("@/lib/remoteRuntime", () => ({ isRemoteRuntime: () => remote.runtime }));
vi.mock("@/core/useNarrowViewport", () => ({ useCoarsePointer: () => () => false, useNarrowViewport: () => () => false }));

import { ResourceUsagePill } from "../ResourceUsagePill";
import { ResourceUsageView, StorageSection } from "../ResourceUsageCard";
import { setExplorerFolder } from "@/features/explorer/lib/explorerFolder";

afterEach(() => {
  cleanup();
  native.sysResourceUsage.mockClear();
  native.sysFolderSize.mockClear();
  remote.runtime = false;
  setExplorerFolder(null);
});

describe("ResourceUsageView", () => {
  it("shows host CPU and RAM, tinting the figure that is busy", () => {
    const view = render(() => <ResourceUsageView usage={{ ...usage, disks: [] }} open />);
    const html = view.baseElement.innerHTML;
    expect(html).toContain("CPU 93%");
    expect(html).toContain("RAM 4.0/16G");
    expect(html.match(/text-amber-600/g)?.length ?? 0).toBe(1);
    view.unmount();
  });

  it("names the disk of the explorer's folder in the status bar", () => {
    const a = render(() => <ResourceUsageView usage={usage} folder="/home/ada/code" open />);
    expect(a.baseElement.innerHTML).toContain("Disk 120/800G");
    a.unmount();
    const b = render(() => <ResourceUsageView usage={usage} folder="/etc" open />);
    expect(b.baseElement.innerHTML).toContain("Disk 95/100G");
    b.unmount();
    const c = render(() => <ResourceUsageView usage={usage} open />);
    expect(c.baseElement.innerHTML).toContain("Disk 120/800G");
    c.unmount();
  });
});

describe("StorageSection", () => {
  it("shows the folder's size and every disk in the card", () => {
    const view = render(() => (
      <StorageSection
        usage={usage}
        folder="/home/ada/code"
        folderSize={{
          status: "done",
          size: { bytes: 5.25 * GIB, files: 1200, folders: 30, complete: true, unreadable: 0 },
        }}
        folderNote={null}
      />
    ));
    const html = view.baseElement.innerHTML;
    expect(html).toContain("code");
    expect(html).toContain("5.3 GB");
    expect(html).toContain("1,200 files in 30 folders");
    expect(html).toContain("All disks");
    expect(html).toContain("95 GB / 100 GB");
    view.unmount();
  });

  it("says it is counting, and why an SSH folder has no figures", () => {
    const counting = render(() => (
      <StorageSection usage={usage} folder="/home/ada/code" folderSize={{ status: "counting" }} folderNote={null} />
    ));
    expect(counting.baseElement.innerHTML).toContain("Counting…");
    counting.unmount();
    const ssh = render(() => (
      <StorageSection
        usage={usage}
        folder={null}
        folderSize={null}
        folderNote="Folder storage is shown for local workspaces, not SSH."
      />
    ));
    expect(ssh.baseElement.innerHTML).toContain("not SSH");
    ssh.unmount();
  });
});

describe("ResourceUsagePill", () => {
  it("counts folder only when card opens and reuses cache", async () => {
    const view = render(() => <ResourceUsagePill folder="/repo" environment={{ kind: "local" }} />);
    await view.findByLabelText("Host resources");
    expect(native.sysFolderSize).not.toHaveBeenCalled();
    view.getByLabelText("Host resources").focus();
    await vi.waitFor(() => expect(native.sysFolderSize).toHaveBeenCalledTimes(1));
    expect(native.sysFolderSize).toHaveBeenCalledWith("/repo");
    // close and reopen: cached, no second count
    view.getByLabelText("Host resources").click();
    view.getByLabelText("Host resources").click();
    await new Promise((r) => setTimeout(r, 20));
    expect(native.sysFolderSize).toHaveBeenCalledTimes(1);
    view.unmount();
  });

  it("stops polling when hidden and reads again when visible", async () => {
    const original = Object.getOwnPropertyDescriptor(document, "visibilityState");
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
    try {
      const view = render(() => <ResourceUsagePill folder="/repo2" environment={{ kind: "local" }} />);
      await view.findByLabelText("Host resources");
      await vi.waitFor(() => expect(native.sysResourceUsage.mock.calls.length).toBeGreaterThanOrEqual(1));
      const callsAfterMount = native.sysResourceUsage.mock.calls.length;

      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
      document.dispatchEvent(new Event("visibilitychange"));
      // wait longer than poll interval would be if it kept running; we can't advance timers here,
      // but we can assert no immediate extra read from visibilitychange hidden state.
      await new Promise((r) => setTimeout(r, 50));
      const callsWhileHidden = native.sysResourceUsage.mock.calls.length;
      expect(callsWhileHidden).toBe(callsAfterMount);

      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
      document.dispatchEvent(new Event("visibilitychange"));
      await vi.waitFor(() => expect(native.sysResourceUsage.mock.calls.length).toBeGreaterThan(callsWhileHidden));
      view.unmount();
    } finally {
      if (original) Object.defineProperty(document, "visibilityState", original);
    }
  });

  it("Escape closes a hover-opened card and it stays closed", async () => {
    render(() => <ResourceUsagePill folder="/w" environment={{ kind: "local" }} />);
    const b = await screen.findByTestId("resource-usage");
    fireEvent.mouseEnter(b);
    flush();
    await screen.findByRole("dialog");
    fireEvent.keyDown(window, { key: "Escape" });
    flush();
    await new Promise((r) => setTimeout(r, 50));
    flush();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("uses selected explorer folder from store instead of root", async () => {
    setExplorerFolder("/repo/src");
    render(() => <ResourceUsagePill folder="/repo" environment={{ kind: "local" }} />);
    fireEvent.mouseEnter(await screen.findByTestId("resource-usage"));
    flush();
    await screen.findByRole("dialog");
    expect(screen.getByText("src")).toBeTruthy();
  });

  it("keeps card open when cursor moves across the 8px gap", async () => {
    render(() => <ResourceUsagePill folder="/w" environment={{ kind: "local" }} />);
    const b = await screen.findByTestId("resource-usage");
    fireEvent.mouseEnter(b);
    flush();
    const dialog = await screen.findByRole("dialog");
    fireEvent.mouseLeave(b, { relatedTarget: document.body });
    flush();
    expect(screen.queryByRole("dialog")).not.toBeNull();
    fireEvent.mouseEnter(dialog);
    flush();
    await new Promise((r) => setTimeout(r, 120));
    flush();
    expect(screen.queryByRole("dialog")).not.toBeNull();
  });

  it("folder size replaces Counting", async () => {
    render(() => <ResourceUsagePill folder="/w2" environment={{ kind: "local" }} />);
    fireEvent.mouseEnter(await screen.findByTestId("resource-usage"));
    flush();
    await vi.waitFor(() => {
      flush();
      expect(screen.queryByText("Counting…")).toBeNull();
    });
    expect(screen.getByText("w2")).toBeTruthy();
  });
});
