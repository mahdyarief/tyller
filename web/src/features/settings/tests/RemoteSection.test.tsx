import type { RemoteContext } from "@/core/remoteWorkspace";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { narrowPage } from "./narrow";

const harness = vi.hoisted(() => ({
  remote: true,
  context: null as RemoteContext | null,
  workspace: { value: undefined as unknown },
  invoke: vi.fn(),
  listen: vi.fn(async () => () => {}),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: harness.invoke,
  isTauri: () => false,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: harness.listen }));
vi.mock("@/core/remoteWorkspace", () => ({
  isRemoteWorkspace: () => harness.remote,
  hasFullAccess: () =>
    harness.context?.grant.input === true &&
    harness.context?.grant.tabs === true &&
    harness.context?.grant.app === true,
  getRemoteContext: () => harness.context,
}));
vi.mock("@/core/state", () => ({ useTopic: () => harness.workspace }));
vi.mock("@/ui/toast", () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}));

import { RemoteSection } from "../RemoteSection";

type Device = {
  id: string;
  name: string;
  lastSeen: number;
  grant: { input: boolean; tabs: boolean; app: boolean };
  grantEpoch: number;
  spaceIds: string[];
  restrictedSpaces?: boolean;
};

const device = (overrides: Partial<Device> = {}): Device => ({
  id: "def456",
  name: "Laptop",
  lastSeen: 1_700_000_000,
  grant: { input: true, tabs: true, app: false },
  grantEpoch: 4,
  spaceIds: ["a"],
  ...overrides,
});

const fullAccess = (): RemoteContext => ({
  session: { id: "sess", label: "remote-abc123", headless: false },
  grant: { input: true, tabs: true, app: true },
  documentNonce: "n",
});

let inventory: Device[] = [];
let inventoryCalls = 0;
let running = true;
let https = true;
let urls: string[] = [];
let refuseUpdate: unknown = null;

function installInvoke() {
  harness.invoke.mockImplementation(
    async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "remote_access_status":
          return {
            running,
            viewers: 0,
            https,
            bind: "tailscale",
            port: 8443,
            urls,
          };
        case "remote_devices_list":
          return [];
        case "remote_devices_inventory":
          inventoryCalls += 1;
          return inventory;
        case "remote_audit_log":
          return [];
        case "remote_pairing_start":
          return { url: "http://x#pair=abc", code: "abc", expiresInSec: 600 };
        case "remote_device_update":
          if (refuseUpdate) throw refuseUpdate;
          return null;
        case "remote_device_set_spaces":
          return {
            id: args?.id,
            grantEpoch: Number(args?.expectedEpoch) + 1,
            spaceIds: args?.spaceIds,
          };
        case "remote_device_revoke":
          return null;
        default:
          return null;
      }
    },
  );
}

beforeEach(() => {
  harness.remote = true;
  harness.context = fullAccess();
  harness.workspace.value = undefined;
  harness.invoke.mockReset();
  harness.listen.mockClear();
  inventory = [];
  inventoryCalls = 0;
  running = true;
  https = true;
  urls = ["http://192.168.1.2:8443"];
  refuseUpdate = null;
  localStorage.clear();
  localStorage.setItem(
    "tyller.remoteAccess.last",
    JSON.stringify({
      bind: "tailscale",
      port: 8443,
      allowPlainLan: false,
      https: true,
    }),
  );
  installInvoke();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("RemoteSection in a browser", () => {
  it("lets a full-access browser change a grant, a Space and delete another device", async () => {
    harness.workspace.value = {
      spaces: [
        { id: "a", name: "Alpha" },
        { id: "b", name: "Beta" },
      ],
    };
    inventory = [
      device({
        id: "abc123",
        name: "This browser",
        grant: { input: true, tabs: true, app: true },
      }),
      device({ restrictedSpaces: true }),
    ];
    const view = render(() => <RemoteSection />);
    fireEvent.click(
      await view.findByRole("button", { name: "Access for Laptop" }),
    );
    const app = await view.findByRole("checkbox", { name: "Laptop App" });
    expect((app as HTMLInputElement).checked).toBe(false);

    fireEvent.change(app, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(harness.invoke).toHaveBeenCalledWith("remote_device_update", {
        id: "def456",
        expectedEpoch: 4,
        grant: { input: true, tabs: true, app: true },
      }),
    );

    const beta = await view.findByRole("checkbox", {
      name: "Laptop space Beta",
    });
    fireEvent.change(beta, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(harness.invoke).toHaveBeenCalledWith("remote_device_set_spaces", {
        id: "def456",
        expectedEpoch: 4,
        spaceIds: ["a", "b"],
      }),
    );

    const all = await view.findByRole("checkbox", {
      name: "Laptop all current and future Spaces",
    });
    fireEvent.change(all, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(harness.invoke).toHaveBeenCalledWith("remote_device_set_spaces", {
        id: "def456",
        expectedEpoch: 4,
        spaceIds: ["a", "b"],
        allSpaces: true,
      }),
    );

    fireEvent.click(view.getByRole("button", { name: "Revoke Laptop" }));
    await screen.findByRole("dialog", { name: "Revoke Laptop?" });
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));
    await vi.waitFor(() =>
      expect(harness.invoke).toHaveBeenCalledWith("remote_device_revoke", {
        id: "def456",
      }),
    );
  });

  it.each(["Cancel", "Escape", "outside"])(
    "dismisses Revoke with %s and restores focus",
    async (method) => {
      inventory = [device()];
      const view = render(() => <RemoteSection />);
      const trigger = await view.findByRole("button", {
        name: "Revoke Laptop",
      });
      trigger.focus();
      fireEvent.click(trigger);
      const dialog = await screen.findByRole("dialog", {
        name: "Revoke Laptop?",
      });
      expect(dialog.textContent).toContain("pair again");
      const cancel = screen.getByRole("button", { name: "Cancel" });
      await vi.waitFor(() => expect(document.activeElement).toBe(cancel));
      if (method === "Escape") fireEvent.keyDown(cancel, { key: "Escape" });
      else if (method === "outside") {
        const overlay = document.querySelector('[data-slot="dialog-overlay"]');
        if (!overlay) throw new Error("Missing dialog overlay");
        fireEvent.pointerDown(overlay, { button: 0, pointerType: "mouse" });
      } else fireEvent.click(cancel);
      await vi.waitFor(() => expect(document.activeElement).toBe(trigger));
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(harness.invoke).not.toHaveBeenCalledWith(
        "remote_device_revoke",
        expect.anything(),
      );
    },
  );

  it("puts Access and Revoke in one menu at phone width", async () => {
    narrowPage();
    inventory = [device()];
    const view = render(() => <RemoteSection />);
    fireEvent.click(
      await view.findByRole("button", { name: "More for Laptop" }),
    );
    fireEvent.click(await screen.findByRole("menuitem", { name: "Access" }));
    expect(
      await view.findByRole("checkbox", { name: "Laptop Type" }),
    ).toBeTruthy();
    expect(view.queryByRole("button", { name: "Revoke Laptop" })).toBeNull();
    const more = view.getByRole("button", { name: "More for Laptop" });
    fireEvent.click(more);
    fireEvent.click(await screen.findByRole("menuitem", { name: "Revoke" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await vi.waitFor(() => expect(document.activeElement).toBe(more));
  });

  it("shows its own row as This device with no controls", async () => {
    inventory = [
      device({
        id: "abc123",
        name: "This browser",
        grant: { input: true, tabs: true, app: true },
      }),
      device(),
    ];
    const view = render(() => <RemoteSection />);
    await view.findByRole("button", { name: "Access for Laptop" });
    const own = view.getByText("This device").closest("li");
    expect(own).toBeTruthy();
    expect(own?.querySelectorAll("input, button")).toHaveLength(0);
    expect(own?.textContent).toContain("Full access");
    expect(view.queryByRole("button", { name: /This browser/ })).toBeNull();
    expect(view.queryAllByRole("button", { name: /^Revoke/ })).toHaveLength(1);
  });

  it("numbers devices with one name and keeps their access closed until asked", async () => {
    inventory = [device(), device({ id: "xyz", spaceIds: [] })];
    const view = render(() => <RemoteSection />);
    const second = await view.findByRole("button", {
      name: "Access for Laptop (2)",
    });
    expect(view.queryByRole("checkbox")).toBeNull();
    expect(second.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(second);
    fireEvent.change(
      await view.findByRole("checkbox", { name: "Laptop (2) App" }),
      { target: { checked: true } },
    );
    await vi.waitFor(() =>
      expect(harness.invoke).toHaveBeenCalledWith(
        "remote_device_update",
        expect.objectContaining({ id: "xyz" }),
      ),
    );
    fireEvent.click(view.getByRole("button", { name: "Revoke Laptop (2)" }));
    await screen.findByRole("dialog", { name: "Revoke Laptop (2)?" });
    expect(harness.invoke).not.toHaveBeenCalledWith(
      "remote_device_revoke",
      expect.anything(),
    );
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));
    expect(
      harness.invoke.mock.calls.filter(
        ([cmd]) => cmd === "remote_device_revoke",
      ),
    ).toEqual([["remote_device_revoke", { id: "xyz" }]]);
  });

  it("lists every address with its own Copy", async () => {
    const writeText = vi.fn(async (_text: string) => undefined);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    urls = [
      "http://100.64.0.1:8443/monitor",
      "http://box.tail1.ts.net:8443/monitor",
    ];
    const view = render(() => <RemoteSection />);
    for (const url of urls) {
      expect(await view.findByText(url)).toBeTruthy();
      fireEvent.click(view.getByRole("button", { name: `Copy ${url}` }));
      expect(writeText).toHaveBeenLastCalledWith(url);
      expect(
        await view.findByRole("button", { name: `Copied ${url}` }),
      ).toBeTruthy();
    }
    vi.unstubAllGlobals();
  });

  it("shows HTTPS as the host reports it, not as this browser last chose it", async () => {
    https = false;
    const view = render(() => <RemoteSection />);
    const row = (await view.findByText("HTTPS")).parentElement?.parentElement;
    await vi.waitFor(() => expect(row?.textContent).toBe("HTTPSOff"));
  });

  it("keeps the read-only list without full access and says what is needed", async () => {
    harness.context = {
      ...fullAccess(),
      grant: { input: false, tabs: true, app: true },
    };
    harness.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "remote_devices_list") {
        return [
          {
            id: "def456",
            name: "Phone",
            createdAt: 1_700_000_000,
            lastSeen: 1_700_000_000,
            grant: { input: true, tabs: false, app: false },
          },
        ];
      }
      if (cmd === "remote_audit_log") return [];
      return { running, viewers: 0, https: true, urls: [] };
    });
    const view = render(() => <RemoteSection />);
    expect(await view.findByText("Phone")).toBeTruthy();
    expect(view.getByText("Changing devices needs full access.")).toBeTruthy();
    expect(view.getByText(/^Can type ·/)).toBeTruthy();
    expect(view.queryByRole("checkbox")).toBeNull();
    expect(view.queryByRole("switch")).toBeNull();
    expect(
      view.queryByRole("button", { name: /^(Access|Revoke|Delete)/ }),
    ).toBeNull();
    expect(harness.invoke).not.toHaveBeenCalledWith("remote_devices_inventory");
  });

  it("shows the listener as plain values with the headless line and keeps pairing", async () => {
    harness.context = {
      ...fullAccess(),
      session: { id: "sess", label: "remote-abc123", headless: true },
    };
    const view = render(() => <RemoteSection />);
    expect(await view.findByText("On · 0 viewers")).toBeTruthy();
    expect(view.queryByRole("switch")).toBeNull();
    expect(view.queryByLabelText("Port")).toBeNull();
    expect(view.queryByRole("button", { name: /^Network/ })).toBeNull();
    expect(view.getByText("8443")).toBeTruthy();
    expect(view.getByText("Tailscale")).toBeTruthy();
    expect(
      view.getByText("Set by the options Tyller was started with."),
    ).toBeTruthy();
    const pair = view.getByRole("button", { name: "Pair a device" });
    expect((pair as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(pair);
    await vi.waitFor(() =>
      expect(harness.invoke).toHaveBeenCalledWith(
        "remote_pairing_start",
        undefined,
        undefined,
      ),
    );
    expect(await view.findByText("abc", { exact: true })).toBeTruthy();
    cleanup();

    harness.context = {
      ...fullAccess(),
      session: { id: "sess", label: "remote-abc123", headless: false },
    };
    const desktop = render(() => <RemoteSection />);
    expect(
      await desktop.findByText("Change this in the Tyller window."),
    ).toBeTruthy();
    expect(desktop.queryByRole("switch")).toBeNull();
  });

  it("on the desktop App turns on Type and Tabs and Type off turns App off", async () => {
    harness.remote = false;
    harness.context = null;
    const target = device({
      grant: { input: false, tabs: false, app: false },
    });
    harness.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "remote_access_status") {
        return {
          running,
          viewers: 0,
          https: true,
          bind: "tailscale",
          port: 8443,
          urls: ["http://192.168.1.2:8443"],
        };
      }
      if (cmd === "remote_devices_inventory") return [target];
      if (cmd === "remote_audit_log") return [];
      if (cmd === "remote_device_update") return null;
      return null;
    });
    const view = render(() => <RemoteSection />);
    fireEvent.click(
      await view.findByRole("button", { name: "Access for Laptop" }),
    );
    const app = await view.findByRole("checkbox", { name: "Laptop App" });
    expect(
      view.getByText(
        "App gives full control of this computer: it turns on Type and Tabs too.",
      ),
    ).toBeTruthy();
    fireEvent.change(app, { target: { checked: true } });
    await vi.waitFor(() =>
      expect(harness.invoke).toHaveBeenCalledWith("remote_device_update", {
        id: "def456",
        expectedEpoch: 4,
        grant: { input: true, tabs: true, app: true },
      }),
    );

    harness.invoke.mockClear();
    cleanup();
    target.grant = { input: true, tabs: true, app: true };
    const typed = render(() => <RemoteSection />);
    fireEvent.click(
      await typed.findByRole("button", { name: "Access for Laptop" }),
    );
    const type = await typed.findByRole("checkbox", { name: "Laptop Type" });
    fireEvent.change(type, { target: { checked: false } });
    await vi.waitFor(() =>
      expect(harness.invoke).toHaveBeenCalledWith("remote_device_update", {
        id: "def456",
        expectedEpoch: 4,
        grant: { input: false, tabs: true, app: false },
      }),
    );
  });

  it("shows the host's error and reloads the list when a change is refused", async () => {
    inventory = [device()];
    refuseUpdate = new Error("device changed elsewhere");
    const view = render(() => <RemoteSection />);
    fireEvent.click(
      await view.findByRole("button", { name: "Access for Laptop" }),
    );
    const app = await view.findByRole("checkbox", { name: "Laptop App" });
    expect(inventoryCalls).toBe(1);
    fireEvent.change(app, { target: { checked: true } });
    expect(await view.findByText("device changed elsewhere")).toBeTruthy();
    await vi.waitFor(() => expect(inventoryCalls).toBe(2));
  });
});
