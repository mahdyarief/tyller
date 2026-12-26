import type { SettingsSnapshot_Serialize } from "@/core/commands";
import { Switch } from "@/ui/switch";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import defaults from "../../../../../src-tauri/crates/tyller-state/src/settings/tests/fixtures/defaults.json";
import { BackgroundTerminalsRow } from "../BackgroundTerminalsRow";
import { SettingsProvider } from "../SettingsForm";

const host = vi.hoisted(() => ({
  status: vi.fn(),
  detached: vi.fn(),
  stop: vi.fn(),
  stopAllDetached: vi.fn(),
  reattach: vi.fn(),
  stopAllHost: vi.fn(),
  setEnabled: vi.fn(),
}));

vi.mock("@/features/terminal/lib/host", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/features/terminal/lib/host")>();
  return {
    ...actual,
    hostStatus: host.status,
    hostDetached: host.detached,
    hostStopDetached: host.stop,
    hostStopAllDetached: host.stopAllDetached,
    hostReattachDetached: host.reattach,
    hostStopAll: host.stopAllHost,
    setHostEnabled: host.setEnabled,
  };
});

vi.mock("@/ui/toast", () => ({
  toast: { error: vi.fn(), message: vi.fn() },
}));

const workspace = vi.hoisted(() => ({
  activeId: "space-a" as string | null,
  settings: {} as unknown as SettingsSnapshot_Serialize,
}));

vi.mock("@/core/state", () => ({
  useTopic: (name: string) => ({
    get value() {
      return name === "workspace"
        ? { activeId: workspace.activeId }
        : workspace.settings;
    },
  }),
}));

const shell = {
  id: 7,
  cwd: "/work/app",
  title: "detached-claude",
  agent: "claude",
  startedMs: 1_700_000_000_000,
  activity: "running" as const,
  instance: "host-a",
};

beforeEach(() => {
  workspace.settings = {
    ...defaults,
    revision: 0,
    schemaVersion: 1,
  } as SettingsSnapshot_Serialize;
});

afterEach(() => {
  cleanup();
  workspace.activeId = "space-a";
  vi.clearAllMocks();
});

it.each([
  {
    button: "Stop",
    title: "Stop detached terminal detached-claude?",
    action: host.stop,
    target: shell,
  },
  {
    button: "Stop all detached (2)",
    title: "Stop all 2 detached terminals?",
    action: host.stopAllDetached,
    target: [shell, { ...shell, id: 8 }],
  },
])("confirms or cancels $button", async ({ button, title, action, target }) => {
  host.status.mockResolvedValue({ running: true });
  host.detached.mockResolvedValue([shell, { ...shell, id: 8 }]);
  const view = render(() => (
    <SettingsProvider>
      <BackgroundTerminalsRow Switch={Switch} />
    </SettingsProvider>
  ));
  const trigger = (await view.findAllByRole("button", { name: button }))[0];
  fireEvent.click(trigger);
  await screen.findByRole("dialog", { name: title });
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(host.stop).not.toHaveBeenCalled();
  expect(host.stopAllDetached).not.toHaveBeenCalled();
  fireEvent.click(trigger);
  await screen.findByRole("dialog", { name: title });
  fireEvent.click(screen.getByRole("button", { name: button }));
  expect(action).toHaveBeenCalledExactlyOnceWith(target);
});

it("reattaches a detached terminal in the active Space", async () => {
  host.status.mockResolvedValue({
    enabled: true,
    running: true,
    version: "1.2.3",
    instance: null,
    shells: 1,
    reason: null,
  });
  host.detached.mockResolvedValue([shell]);
  host.reattach.mockResolvedValue(55);
  const view = render(() => (
    <SettingsProvider>
      <BackgroundTerminalsRow Switch={Switch} />
    </SettingsProvider>
  ));
  const reattach = await view.findByRole("button", { name: "Reattach" });
  workspace.activeId = "space-b";
  fireEvent.click(reattach);
  await vi.waitFor(() =>
    expect(host.reattach).toHaveBeenCalledWith(shell, "space-b"),
  );
});

it("passes a null Space when the workspace has no active Space", async () => {
  host.status.mockResolvedValue({
    enabled: true,
    running: true,
    version: "1.2.3",
    instance: null,
    shells: 1,
    reason: null,
  });
  host.detached.mockResolvedValue([shell]);
  host.reattach.mockResolvedValue(55);
  workspace.activeId = null;
  const view = render(() => (
    <SettingsProvider>
      <BackgroundTerminalsRow Switch={Switch} />
    </SettingsProvider>
  ));
  const reattach = await view.findByRole("button", { name: "Reattach" });
  fireEvent.click(reattach);
  await vi.waitFor(() =>
    expect(host.reattach).toHaveBeenCalledWith(shell, null),
  );
});
