// §9.3: native Open folder uses workspace_pick_folder and creates a space.
import { commands, type SpaceMeta_Serialize } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { SpaceSwitcher } from "@/features/spaces/SpaceSwitcher";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const nativeAdmin = vi.hoisted(() => ({
  workspacePickFolder: vi.fn(),
  remoteDevicesInventory: vi.fn(),
  remoteDeviceUpdate: vi.fn(),
  remoteDeviceSetSpaces: vi.fn(),
  remoteDeviceRevoke: vi.fn(),
  remoteAccessStatus: vi.fn(),
  remoteAccessStart: vi.fn(),
  remoteAccessStop: vi.fn(),
  remotePairingStart: vi.fn(),
}));
vi.mock("@/features/web-remote/nativeAdmin", () => nativeAdmin);
vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => true,
  invoke: vi.fn(async () => null),
}));
vi.mock("@/core/commands", () => ({
  commands: { workspaceCommand: vi.fn().mockResolvedValue(null) },
}));
vi.mock("@/core/state", () => ({
  useTopic() {
    return {
      get value() {
        return undefined;
      },
    };
  },
}));
vi.mock("@/ui/toast", () => ({ toast: { error: vi.fn() } }));

function space(id: string, name: string): SpaceMeta_Serialize {
  return {
    id,
    name,
    root: "/work",
    env: { kind: "local" },
    createdAt: null,
    updatedAt: null,
  };
}

beforeEach(() => {
  setRemoteContext(null);
  nativeAdmin.workspacePickFolder.mockResolvedValue("/picked/root");
});

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.clearAllMocks();
  nativeAdmin.workspacePickFolder.mockReset();
});

it("native Open folder calls workspace_pick_folder and creates a space at the pick", async () => {
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={[space("a", "First")]}
      activeId="a"
      onClose={vi.fn()}
      root="/work"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  fireEvent.click(dialog.getByRole("button", { name: /Open folder/ }));
  expect(nativeAdmin.workspacePickFolder).toHaveBeenCalledWith("/work");
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
      kind: "createSpace",
      name: "root",
      root: "/picked/root",
      env: { kind: "local" },
    }),
  );
});

it("native Open folder uses local env even when active space is ssh", async () => {
  const ssh: SpaceMeta_Serialize = {
    id: "a",
    name: "First",
    root: "/work",
    env: { kind: "ssh", host: "box" },
    createdAt: null,
    updatedAt: null,
  };
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={[ssh]}
      activeId="a"
      onClose={vi.fn()}
      root="/work"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  fireEvent.click(dialog.getByRole("button", { name: /Open folder/ }));
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
      kind: "createSpace",
      name: "root",
      root: "/picked/root",
      env: { kind: "local" },
    }),
  );
});
