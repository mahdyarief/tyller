// Rows 175-190: native remote-access pill lifecycle + device admin.
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";

const tauriInvoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({
  invoke: tauriInvoke,
  isTauri: () => false,
}));

import {
  RemoteAccessPill,
  type RemoteAccessBridge,
  type RemoteAccessInfo,
} from "../RemoteAccessPill";

import type { DeviceInventoryEntry as Device } from "../nativeAdmin";

const device = (overrides: Partial<Device> = {}): Device => ({
  id: "dev-1",
  name: "Phone",
  lastSeen: 1_700_000_000,
  grant: { input: true, tabs: true, app: false },
  grantEpoch: 4,
  spaceIds: ["a"],
  ...overrides,
});

function makeBridge(
  initial: RemoteAccessInfo = { running: false, viewers: 0, https: false, urls: [] },
) {
  const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
  let info = initial;
  const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    if (cmd === "remote_access_status") return info;
    if (cmd === "remote_access_start") {
      info = { running: true, viewers: 0, https: true, urls: ["https://phone"] };
      return info;
    }
    if (cmd === "remote_access_stop") {
      info = { ...info, running: false, viewers: 0 };
      return null;
    }
    if (cmd === "remote_device_update") return null;
    if (cmd === "remote_device_revoke") return null;
    return null;
  });
  const unlisten = vi.fn();
  const bridge: RemoteAccessBridge = {
    invoke: invoke as RemoteAccessBridge["invoke"],
    listen: vi.fn(async () => unlisten),
    openSettings: vi.fn(),
  };
  return { bridge, invoke, calls, unlisten };
}

afterEach(() => {
  cleanup();
  tauriInvoke.mockReset();
});

describe("RemoteAccessPill", () => {
  it("starts with the port/bind/plain-lan/https arguments and all camelCase keys", async () => {
    const { bridge, invoke } = makeBridge();
    const view = render(() => (
      <RemoteAccessPill
        bridge={bridge}
        bind="tailscale"
        port={8443}
        allowPlainLan={true}
        https={true}
      />
    ));
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    const pill = view.getByRole("button", { name: "Remote access off" });
    expect(pill.textContent?.trim()).toBe("Remote");
    fireEvent.click(pill);
    const toggle = await view.findByRole("switch", { name: "Toggle remote access" });
    fireEvent.change(toggle, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("remote_access_start", {
        bind: "tailscale",
        port: 8443,
        allowPlainLan: true,
        https: true,
      }),
    );
    expect(await view.findByText("Remote")).toBeTruthy();
  });

  it("says so when an address could not be copied", async () => {
    // jsdom has neither navigator.clipboard nor the copy command.
    const { bridge } = makeBridge({
      running: true,
      viewers: 0,
      urls: ["http://box:1"],
    });
    const view = render(() => <RemoteAccessPill bridge={bridge} />);
    fireEvent.click(await view.findByRole("button", { name: /^Remote access/ }));
    fireEvent.click(await view.findByRole("button", { name: "Copy http://box:1" }));
    expect((await view.findByRole("alert")).textContent).toContain(
      "Couldn't copy",
    );
  });

  it("toggling a grant calls remote_device_update", async () => {
    tauriInvoke.mockResolvedValue([device()]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => <RemoteAccessPill bridge={bridge} />);
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    const appGrant = await view.findByRole("checkbox", { name: "Phone App" });
    fireEvent.change(appGrant, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("remote_device_update", {
        id: "dev-1",
        expectedEpoch: 4,
        grant: { input: true, tabs: true, app: true },
      }),
    );
  });

  it("turning App on sends all three rights and explains it", async () => {
    tauriInvoke.mockResolvedValue([
      device({ grant: { input: false, tabs: true, app: false } }),
    ]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => <RemoteAccessPill bridge={bridge} />);
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    const appGrant = await view.findByRole("checkbox", { name: "Phone App" });
    expect(
      view.getByText(
        "App gives full control of this computer: it turns on Type and Tabs too.",
      ),
    ).toBeTruthy();
    fireEvent.change(appGrant, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("remote_device_update", {
        id: "dev-1",
        expectedEpoch: 4,
        grant: { input: true, tabs: true, app: true },
      }),
    );
  });

  it("turning Type off while App is on sends app false as well", async () => {
    tauriInvoke.mockResolvedValue([
      device({ grant: { input: true, tabs: true, app: true } }),
    ]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => <RemoteAccessPill bridge={bridge} />);
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    const inputGrant = await view.findByRole("checkbox", { name: "Phone Type" });
    fireEvent.change(inputGrant, { target: { checked: false } });
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("remote_device_update", {
        id: "dev-1",
        expectedEpoch: 4,
        grant: { input: false, tabs: true, app: false },
      }),
    );
  });

  it("a stale rights switch reloads the list and does not resend", async () => {
    tauriInvoke.mockResolvedValueOnce([device()]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => <RemoteAccessPill bridge={bridge} />);
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    const appGrant = await view.findByRole("checkbox", { name: "Phone App" });
    invoke.mockRejectedValueOnce(new Error("stale_epoch"));
    tauriInvoke.mockResolvedValueOnce([device({ grantEpoch: 5 })]);
    fireEvent.change(appGrant, { target: { checked: true } });
    await vi.waitFor(() => expect(tauriInvoke).toHaveBeenCalledTimes(2));
    expect(
      invoke.mock.calls.filter(([cmd]) => cmd === "remote_device_update"),
    ).toHaveLength(1);
    expect(
      invoke.mock.calls.filter(([cmd]) => cmd === "remote_device_update")[0],
    ).toEqual([
      "remote_device_update",
      {
        id: "dev-1",
        expectedEpoch: 4,
        grant: { input: true, tabs: true, app: true },
      },
    ]);
    expect(tauriInvoke).toHaveBeenNthCalledWith(1, "remote_devices_inventory");
    expect(tauriInvoke).toHaveBeenNthCalledWith(2, "remote_devices_inventory");
    expect(await view.findByText("Device changed, try again")).toBeTruthy();
    expect(
      (view.getByRole("checkbox", { name: "Phone App" }) as HTMLInputElement)
        .checked,
    ).toBe(false);
  });

  it("grants one orchestration action only on an assigned Space with the current epoch", async () => {
    tauriInvoke.mockResolvedValue([device({ grant: { input: true, tabs: true, app: true } })]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => (
      <RemoteAccessPill bridge={bridge} spaces={[{ id: "a", name: "Alpha" }, { id: "b", name: "Beta" }]} />
    ));
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    fireEvent.click(await view.findByRole("button", { name: "Orchestration permissions for Phone in Alpha" }));
    expect(view.queryByRole("button", { name: /permissions for Phone in Beta/ })).toBeNull();
    const manage = await view.findByRole("checkbox", { name: "Phone Alpha manage" });
    expect((manage as HTMLInputElement).checked).toBe(false);
    tauriInvoke.mockRejectedValueOnce(new Error("stale_epoch"));
    fireEvent.change(manage, { target: { checked: true } });
    expect(await view.findByText(/stale_epoch/)).toBeTruthy();
    expect(tauriInvoke).toHaveBeenCalledWith("remote_device_set_orchestration", {
      id: "dev-1", spaceId: "a", expectedEpoch: 4,
      grant: { view: false, manage: true, approve: false, cliDecisions: false, takeover: false, assign: false, stop: false, usageRead: false, usageQuota: false },
    });
    expect((view.getByRole("checkbox", { name: "Phone Alpha manage" }) as HTMLInputElement).checked).toBe(false);
  });

  it("grants CLI decisions distinctly from approve while preserving other actions", async () => {
    tauriInvoke.mockResolvedValue([
      device({
        grant: { input: true, tabs: true, app: true },
        orchestration: { a: { view: false, manage: true, approve: true, cliDecisions: false, takeover: false, assign: false, stop: false, usageRead: false, usageQuota: false } },
      }),
    ]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => (
      <RemoteAccessPill bridge={bridge} spaces={[{ id: "a", name: "Alpha" }]} />
    ));
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    fireEvent.click(await view.findByRole("button", { name: "Orchestration permissions for Phone in Alpha" }));
    const decisions = await view.findByRole("checkbox", { name: "Phone Alpha CLI decisions" });
    expect((decisions as HTMLInputElement).checked).toBe(false);
    expect(view.getByText("CLI decisions").closest("label")?.getAttribute("title")).toBe(
      "Allows approving or denying CLI tool requests in this Space",
    );
    fireEvent.change(decisions, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(tauriInvoke).toHaveBeenCalledWith("remote_device_set_orchestration", {
        id: "dev-1", spaceId: "a", expectedEpoch: 4,
        grant: { view: false, manage: true, approve: true, cliDecisions: true, takeover: false, assign: false, stop: false, usageRead: false, usageQuota: false },
      }),
    );
  });

  it("grants usage read and quota independently of orchestration view", async () => {
    tauriInvoke.mockResolvedValue([device({ grant: { input: true, tabs: true, app: true } })]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => (
      <RemoteAccessPill bridge={bridge} spaces={[{ id: "a", name: "Alpha" }]} />
    ));
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    fireEvent.click(await view.findByRole("button", { name: "Orchestration permissions for Phone in Alpha" }));
    const read = await view.findByRole("checkbox", { name: "Phone Alpha Usage read" });
    expect(view.getByRole("checkbox", { name: "Phone Alpha Usage quota" })).toBeTruthy();
    expect((view.getByRole("checkbox", { name: "Phone Alpha view" }) as HTMLInputElement).checked).toBe(false);
    expect((read as HTMLInputElement).checked).toBe(false);
    fireEvent.change(read, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(tauriInvoke).toHaveBeenCalledWith("remote_device_set_orchestration", {
        id: "dev-1", spaceId: "a", expectedEpoch: 4,
        grant: { view: false, manage: false, approve: false, cliDecisions: false, takeover: false, assign: false, stop: false, usageRead: true, usageQuota: false },
      }),
    );
  });

  it("shows the automatic permissions of full access and saves a change on top of them", async () => {
    const automatic = { view: true, manage: true, approve: true, cliDecisions: false, takeover: true, assign: true, stop: true, usageRead: false, usageQuota: false };
    const full = { grant: { input: true, tabs: true, app: true } };
    tauriInvoke.mockResolvedValue([device({ ...full, orchestration: { a: automatic } })]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => (
      <RemoteAccessPill bridge={bridge} spaces={[{ id: "a", name: "Alpha" }]} />
    ));
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    fireEvent.click(await view.findByRole("button", { name: "Orchestration permissions for Phone in Alpha" }));
    const box = (name: string) =>
      view.getByRole("checkbox", { name: `Phone Alpha ${name}` }) as HTMLInputElement;
    await view.findByRole("checkbox", { name: "Phone Alpha view" });
    for (const name of ["view", "manage", "approve", "takeover", "assign", "stop"])
      expect(box(name).checked, name).toBe(true);
    for (const name of ["CLI decisions", "Usage read", "Usage quota"])
      expect(box(name).checked, name).toBe(false);

    const saved = { ...automatic, stop: false };
    tauriInvoke.mockResolvedValue([device({ ...full, grantEpoch: 5, orchestration: { a: saved } })]);
    fireEvent.change(box("stop"), { target: { checked: false } });
    await vi.waitFor(() => expect(box("stop").checked).toBe(false));
    expect(tauriInvoke).toHaveBeenCalledWith("remote_device_set_orchestration", {
      id: "dev-1", spaceId: "a", expectedEpoch: 4, grant: saved,
    });
    expect(box("view").checked).toBe(true);
  });

  it("restores automatic access even when the selected list already includes every Space", async () => {
    tauriInvoke.mockResolvedValue([device({ restrictedSpaces: true })]);
    const { bridge } = makeBridge();
    const view = render(() => (
      <RemoteAccessPill bridge={bridge} spaces={[{ id: "a", name: "Alpha" }]} />
    ));
    fireEvent.click(await view.findByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    const all = await view.findByRole("checkbox", { name: "Phone all current and future Spaces" });
    fireEvent.change(all, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(tauriInvoke).toHaveBeenCalledWith("remote_device_set_spaces", {
        id: "dev-1", expectedEpoch: 4, spaceIds: ["a"], allSpaces: true,
      }),
    );
  });

  it("assigning a space sends expectedEpoch and the merged space ids", async () => {
    tauriInvoke.mockResolvedValue([device()]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => (
      <RemoteAccessPill
        bridge={bridge}
        spaces={[
          { id: "a", name: "Alpha" },
          { id: "b", name: "Beta" },
        ]}
      />
    ));
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    const beta = await view.findByRole("checkbox", { name: "Phone space Beta" });
    fireEvent.change(beta, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(tauriInvoke).toHaveBeenCalledWith("remote_device_set_spaces", {
        id: "dev-1",
        expectedEpoch: 4,
        spaceIds: ["a", "b"],
      }),
    );
  });

  it("opens the popover upward with a scrollable height cap", async () => {
    const { bridge, invoke } = makeBridge();
    const view = render(() => <RemoteAccessPill bridge={bridge} />);
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    const dialog = await view.findByRole("dialog", { name: "Remote access" });
    const classes = dialog.getAttribute("class") ?? "";
    expect(classes).toContain("bottom-full");
    expect(classes).not.toContain("top-full");
    expect(classes).toContain("max-h-[70vh]");
    expect(classes).toContain("overflow-y-auto");
  });

  it("opens Settings and closes the panel from Open Settings → Remote", async () => {
    const { bridge, invoke } = makeBridge();
    const view = render(() => <RemoteAccessPill bridge={bridge} />);
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    await view.findByRole("dialog", { name: "Remote access" });
    fireEvent.click(view.getByRole("button", { name: "Open Settings → Remote" }));
    expect(bridge.openSettings).toHaveBeenCalledExactlyOnceWith();
    await vi.waitFor(() =>
      expect(view.queryByRole("dialog", { name: "Remote access" })).toBeNull(),
    );
  });

  it("stale_epoch refetches devices and shows the retry notice", async () => {
    tauriInvoke.mockResolvedValueOnce([device()]);
    tauriInvoke.mockRejectedValueOnce(new Error("stale_epoch"));
    tauriInvoke.mockResolvedValueOnce([device({ grantEpoch: 5 })]);
    const { bridge, invoke } = makeBridge();
    const view = render(() => (
      <RemoteAccessPill bridge={bridge} spaces={[{ id: "a", name: "Alpha" }]} />
    ));
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_access_status"));
    fireEvent.click(view.getByRole("button", { name: "Remote access off" }));
    fireEvent.click(await view.findByRole("button", { name: "Access for Phone" }));
    const alpha = await view.findByRole("checkbox", { name: "Phone space Alpha" });
    fireEvent.change(alpha, { target: { checked: false } });
    await vi.waitFor(() => expect(tauriInvoke).toHaveBeenCalledTimes(3));
    expect(tauriInvoke).toHaveBeenNthCalledWith(1, "remote_devices_inventory");
    expect(tauriInvoke).toHaveBeenNthCalledWith(2, "remote_device_set_spaces", {
      id: "dev-1",
      expectedEpoch: 4,
      spaceIds: [],
    });
    expect(tauriInvoke).toHaveBeenNthCalledWith(3, "remote_devices_inventory");
    expect(await view.findByText("Device changed, try again")).toBeTruthy();
  });
});
