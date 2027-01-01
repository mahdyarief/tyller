// @vitest-environment jsdom
import { App } from "@/app/App";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { loadAllowedCommands } from "./remoteAppHarness";

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => true,
}));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/event")>()),
  listen: vi.fn(async () => vi.fn()),
}));
vi.mock("@/features/theme/ThemeProvider", () => ({
  useTheme: () => ({ themeId: "tyller-default", customThemes: [] }),
}));
vi.mock("@tauri-apps/api/path", () => ({
  homeDir: vi.fn(async () => "/home"),
}));
vi.mock("@/core/state", () => ({
  useTopic: vi.fn(),
  useStateStreamToken: () => () => "session",
}));
vi.mock("@/features/settings/appearance/themeEditBridge", () => ({
  installThemeEditing: vi.fn(),
}));
vi.mock("@/app/windowLifecycle", () => ({
  createWindowLifecycle: () => ({
    close: { pending: () => null, request: vi.fn(), cancel: vi.fn() },
  }),
}));
vi.mock("@/core/commands", async () => {
  const { makeGuardedCommand } = await import("./remoteAppHarness");
  return {
    commands: makeGuardedCommand(),
    setRenderedWorkspaceStamp: vi.fn(),
    renderedWorkspaceStamp: vi.fn(() => null),
    useWorkspaceStamp: vi.fn(() => () => null),
    untrack: (fn: unknown) => (fn as () => void)(),
  };
});
vi.mock("@/web/remoteApi", () => ({
  scmOpenScoped: vi.fn(async () => null),
  fsReadFileScoped: vi.fn(async () => null),
  fsListDirsScoped: vi.fn(async () => null),
  gitDiffScoped: vi.fn(async () => null),
  sysResourceSnapshot: vi.fn(async () => null),
}));

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  vi.mocked(useTopic).mockImplementation(((name: string) => {
    if (name === "workspace") {
      return { value: { activeId: "a", spaces: [{ id: "a", name: "Project", root: "/work", env: { kind: "local" } }] } };
    }
    if (name === "space:a") return { value: { activeTabId: 1, tabMru: [1], tabs: [] } };
    return {};
  }) as never);
});

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

it("remote /app/ renders with the strict (allowlist-guarded) command mock", async () => {
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  expect(view.getByRole("button", { name: "Command palette" })).toBeTruthy();
  expect(view.getByRole("button", { name: "Settings" })).toBeTruthy();
});

it("guard: the allowlist is read from Rust and contains key commands, excludes native exceptions", () => {
  const allowed = loadAllowedCommands();
  expect(allowed.has("workspace_command")).toBe(true);
  expect(allowed.has("scm_open")).toBe(true);
  expect(allowed.has("ai_start_turn")).toBe(false);
  expect(allowed.has("open_settings_window")).toBe(false);
  expect(allowed.has("secrets_get")).toBe(false);
});

it("guard: a non-allowed command rejects under the strict mock", async () => {
  const mod = await import("@/core/commands");
  await expect((mod.commands as Record<string, (...a: unknown[]) => Promise<unknown>>).openSettingsWindow()).rejects.toThrow(/not permitted/);
});

it("remote /app/ opens settings and palette without invoking disallowed commands", async () => {
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  view.getByRole("button", { name: "Settings" }).click();
  expect(location.hash).toBe("#settings");
  location.hash = "";
  view.getByRole("button", { name: "Command palette" }).click();
});

it("remote /app/ shows Settings as a dialog that Escape closes", async () => {
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  const opener = view.getByRole("button", { name: "Settings" });
  opener.focus();
  opener.click();
  const dialog = await screen.findByRole("dialog", { name: "Settings" });
  const general = await screen.findByRole("tab", { name: "General" });
  await vi.waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
  fireEvent.keyDown(general, { key: "Escape" });
  await vi.waitFor(() => {
    expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull();
    expect(document.activeElement).toBe(opener);
  });
  expect(location.hash).toBe("");
});

it("keeps the built-in assistant out of the remote workspace", async () => {
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  expect(view.queryByTitle("Open AI agent")).toBeNull();
  view.unmount();
});
