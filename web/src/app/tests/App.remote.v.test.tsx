// @vitest-environment jsdom
import { App } from "@/app/App";
import { commands } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { toast } from "@/ui/toast";
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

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
vi.mock("@/ui/toast", () => ({
  toast: { error: vi.fn(), success: vi.fn() },
}));
vi.mock("@/app/windowLifecycle", () => ({
  createWindowLifecycle: () => ({
    close: { pending: () => null, request: vi.fn(), cancel: vi.fn() },
  }),
}));
vi.mock("@/core/commands", () => ({
  commands: {
    openSettingsWindow: vi.fn(async () => null),
    controlFrontendReady: vi.fn(async () => {}),
    workspaceCommand: vi.fn(async () => null),
    scmGetTarget: vi.fn(async () => null),
    scmPlanContext: vi.fn(async () => ({ live: true, summaryPath: "/work", graphPath: "/work" })),
    fsWarmIndex: vi.fn(async () => null),
    paletteQuery: vi.fn(),
    paletteRecordUse: vi.fn(async () => null),
    scmOpen: vi.fn(async () => ({ summaryTopic: "git:1", repoRoot: "/work" })),
    ptyShellName: vi.fn(async () => "sh"),
    ptyListShells: vi.fn(async () => []),
    hostSetEnabled: vi.fn(async () => null),
    explorerOpen: vi.fn(async () => "root-id"),
  },
  setRenderedWorkspaceStamp: vi.fn(),
  renderedWorkspaceStamp: vi.fn(() => null),
  useWorkspaceStamp: vi.fn(() => () => null),
}));
vi.mock("@/web/remoteApi", () => ({
  scmOpenScoped: vi.fn(async () => null),
  fsReadFileScoped: vi.fn(async () => null),
  fsListDirsScoped: vi.fn(async () => null),
  gitDiffScoped: vi.fn(async () => null),
  sysResourceSnapshot: vi.fn(async () => null),
}));

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });
  setRemoteContext({ session: { id: "s1", label: "remote-1" }, grant: { input: true, tabs: true, app: true }, documentNonce: "a".repeat(32) });
  vi.mocked(useTopic).mockImplementation(((name: string) => {
    if (name === "workspace") {
      return { value: { activeId: "a", spaces: [{ id: "a", name: "Project", root: "/work", env: { kind: "local" } }, { id: "b", name: "Other", root: "/work2", env: { kind: "local" } }] } };
    }
    if (name === "space:a") {
      return { value: { activeTabId: 1, tabMru: [1], tabs: [] } };
    }
    if (name === "settings") {
      return { value: { customEndpoints: [{ baseURL: "http://x", modelId: "m" }] } };
    }
    return {};
  }) as never);
});

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

it("remote /app/ asks before it deletes a space with open tabs", async () => {
  vi.mocked(commands.workspaceCommand).mockRejectedValueOnce({
    code: "confirmation_required",
    message: "3 open tabs",
  });
  render(() => <App />);
  await vi.dynamicImportSettled();
  fireEvent.keyDown(window, { key: "s", shiftKey: true, ctrlKey: true });
  const dialog = await screen.findByRole("dialog", { name: "Spaces" });
  fireEvent.click(within(dialog).getAllByLabelText("Delete space")[0]);
  const ask = await screen.findByRole("alertdialog", { name: "Delete Space?" });
  expect(ask.textContent).toMatch(/"[^"]+" has 3 open tabs\. Deleting it closes them/);
  expect(vi.mocked(toast.error)).not.toHaveBeenCalled();
  fireEvent.click(within(ask).getByRole("button", { name: "Delete" }));
  await vi.waitFor(() =>
    expect(vi.mocked(commands.workspaceCommand)).toHaveBeenLastCalledWith({
      kind: "removeSpace",
      spaceId: "a",
      confirmed: true,
    }),
  );
});

it("remote /app/ respects host confirmation with zero tabs and can cancel", async () => {
  vi.mocked(commands.workspaceCommand).mockRejectedValueOnce({
    code: "confirmation_required",
    message: "0 open tabs",
  });
  render(() => <App />);
  await vi.dynamicImportSettled();
  fireEvent.keyDown(window, { key: "s", shiftKey: true, ctrlKey: true });
  const dialog = await screen.findByRole("dialog", { name: "Spaces" });
  fireEvent.click(within(dialog).getAllByLabelText("Delete space")[0]);
  const ask = await screen.findByRole("alertdialog", { name: "Delete Space?" });
  expect(ask.textContent).toContain("permanently deletes this Space’s Coordinator chat and memory");
  expect(ask.textContent).toContain("Project files are kept");
  fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
  expect(commands.workspaceCommand).not.toHaveBeenCalledWith(expect.objectContaining({ confirmed: true }));
});

it("remote /app/ removes an empty space at once", async () => {
  render(() => <App />);
  await vi.dynamicImportSettled();
  fireEvent.keyDown(window, { key: "s", shiftKey: true, ctrlKey: true });
  const dialog = await screen.findByRole("dialog", { name: "Spaces" });
  const del = within(dialog).getAllByLabelText("Delete space")[0];
  fireEvent.click(del);
  await vi.waitFor(() =>
    expect(vi.mocked(commands.workspaceCommand)).toHaveBeenCalledTimes(1),
  );
  expect(vi.mocked(commands.workspaceCommand)).toHaveBeenCalledWith({
    kind: "removeSpace",
    spaceId: "a",
    confirmed: false,
  });
  // no confirm dialog
  expect(screen.queryByRole("dialog", { name: /confirm/i })).toBeNull();
});

it("remote /app/ remove space server rejection shows toast", async () => {
  vi.mocked(commands.workspaceCommand).mockRejectedValueOnce(new Error("nope"));
  render(() => <App />);
  await vi.dynamicImportSettled();
  fireEvent.keyDown(window, { key: "s", shiftKey: true, ctrlKey: true });
  const dialog = await screen.findByRole("dialog", { name: "Spaces" });
  const del = within(dialog).getAllByLabelText("Delete space")[0];
  fireEvent.click(del);
  await vi.waitFor(() =>
    expect(vi.mocked(toast.error)).toHaveBeenCalled(),
  );
});

it("keeps the built-in assistant out of the remote workspace", async () => {
  const view = render(() => <App />);
  await vi.dynamicImportSettled();
  expect(view.queryByTitle("Open AI agent")).toBeNull();
  view.unmount();
});
