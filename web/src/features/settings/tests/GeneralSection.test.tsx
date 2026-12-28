import { commands, type SettingsSnapshot_Serialize } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { toast } from "@/ui/toast";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import defaults from "../../../../../src-tauri/crates/tyller-state/src/settings/tests/fixtures/defaults.json";
import { GeneralSection } from "../GeneralSection";
import { SettingsProvider } from "../SettingsForm";

vi.mock("@/ui/toast", () => ({ toast: { error: vi.fn() } }));

const topic = vi.hoisted(() => ({
  read: () => ({}) as unknown as SettingsSnapshot_Serialize,
  workspace: (): { activeId: string | null } => ({ activeId: "space-a" }),
}));
vi.mock("@/core/state", () => ({
  useTopic: (name: string) => ({
    get value() {
      return name === "settings" ? topic.read() : topic.workspace();
    },
  }),
}));
vi.mock("@/core/commands", () => ({
  commands: {
    settingsUpdate: vi.fn(async () => 1),
    ptyListShells: vi.fn(async () => [
      { name: "Fish", path: "/opt/bin/fish", integrated: true },
    ]),
    wslListDistros: vi.fn(async () => [{ name: "Debian" }]),
  },
}));
vi.mock("@tauri-apps/plugin-autostart", () => ({
  isEnabled: vi.fn(async () => false),
  enable: vi.fn(async () => {}),
  disable: vi.fn(async () => {}),
}));

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.clearAllMocks();
});

it("renders the resume agents toggle", async () => {
  topic.read = () =>
    ({
      ...defaults,
      revision: 0,
      schemaVersion: 1,
    }) as SettingsSnapshot_Serialize;
  const view = render(() => (
    <SettingsProvider>
      <GeneralSection />
    </SettingsProvider>
  ));
  await vi.waitFor(() =>
    expect(view.getByText("Resume agents after a restart")).toBeTruthy(),
  );
  const sw = view.getByRole("switch", {
    name: "Resume agents after a restart",
  });
  expect(sw).toBeTruthy();
});

it("background terminals row is a switch that saves the setting and tells the host", async () => {
  const [prefs] = createSignal({
    ...defaults,
    revision: 0,
    schemaVersion: 1,
    terminalHost: false,
  } as SettingsSnapshot_Serialize);
  topic.read = prefs;
  const status = {
    enabled: true,
    running: true,
    version: "1.2.3",
    instance: null,
    shells: 2,
    reason: null,
  };
  Object.assign(commands, {
    hostStatus: vi.fn(async () => status),
    hostDetached: vi.fn(async () => [
      {
        id: 7,
        cwd: "/work",
        title: null,
        agent: "claude",
        startedMs: 0,
        instance: "host-1",
        activity: "running",
      },
    ]),
    hostSetEnabled: vi.fn(async () => status),
  });
  const view = render(() => (
    <SettingsProvider>
      <GeneralSection />
    </SettingsProvider>
  ));
  const toggle = await view.findByRole("switch", {
    name: "Background terminals",
  });
  await view.findByText("2 running · v1.2.3");
  await view.findByText("terminal 7 · /work · claude · process running");
  fireEvent.click(toggle);
  await vi.waitFor(() =>
    expect(commands.hostSetEnabled).toHaveBeenCalledWith(true),
  );
  expect(vi.mocked(commands.settingsUpdate).mock.calls[0][0]).toMatchObject({
    terminalHost: true,
  });
});

it("resume agents toggle sends a settings patch when clicked", async () => {
  const [prefs] = createSignal({
    ...defaults,
    revision: 0,
    schemaVersion: 1,
    terminalResumeAgents: true,
  } as SettingsSnapshot_Serialize);
  topic.read = prefs;
  const view = render(() => (
    <SettingsProvider>
      <GeneralSection />
    </SettingsProvider>
  ));
  const toggle = await vi.waitFor(() =>
    view.getByRole("switch", { name: /Resume agents after a restart/ }),
  );
  expect(toggle).toBeTruthy();
  fireEvent.click(toggle);
  await vi.waitFor(() => expect(commands.settingsUpdate).toHaveBeenCalled());
});

it("renders settings from the topic and sends typed patches for terminal and appearance changes", async () => {
  const [prefs, setPrefs] = createSignal({
    ...defaults,
    revision: 0,
    schemaVersion: 1,
    terminalShell: "/opt/bin/fish",
    defaultWorkspaceEnv: "wsl:Ubuntu",
    terminalScrollSpeed: 1.2,
  } as SettingsSnapshot_Serialize);
  topic.read = prefs;
  const view = render(() => (
    <SettingsProvider>
      <GeneralSection />
    </SettingsProvider>
  ));
  const shell = view.getByRole("button", { name: /Integrated terminal shell/ });
  const environment = view.getByRole("button", {
    name: /Workspace environment/,
  });
  await vi.waitFor(() => {
    expect(shell.textContent).toBe("Fish");
    expect(environment.textContent).toBe("Ubuntu (unavailable)");
  });
  expect(view.getByRole("button", { name: /Scroll speed/ }).textContent).toBe(
    "1.2x",
  );

  fireEvent.keyDown(shell, { key: "Enter" });
  // The first open loads SelectSurface asynchronously.
  const listbox = await screen.findByRole("listbox", {}, { timeout: 5000 });
  fireEvent.click(within(listbox).getByRole("option", { name: "Auto" }));
  await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
  expect(commands.settingsUpdate).toHaveBeenLastCalledWith(
    { terminalShell: "" },
    null,
  );
  fireEvent.keyDown(environment, { key: "Enter" });
  fireEvent.click(await screen.findByRole("option", { name: "WSL: Debian" }));
  await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
  expect(commands.settingsUpdate).toHaveBeenLastCalledWith(
    { defaultWorkspaceEnv: "wsl:Debian" },
    null,
  );

  fireEvent.input(await view.findByRole("slider", { name: "UI zoom level" }), {
    target: { value: "1.25" },
  });
  expect(commands.settingsUpdate).toHaveBeenLastCalledWith(
    { zoomLevel: 1.25 },
    null,
  );
  flush();
  expect(view.getByText("125%")).toBeTruthy();
  setPrefs((previous) => ({ ...previous, zoomLevel: 1.3, revision: 2 }));
  await vi.waitFor(() => expect(view.getByText("130%")).toBeTruthy());

  const dark = view.getByRole("button", { name: "Dark" });
  dark.click();
  expect(commands.settingsUpdate).toHaveBeenLastCalledWith(
    { theme: "dark" },
    null,
  );
  expect(dark.getAttribute("aria-pressed")).toBe("false");
  setPrefs((previous) => ({ ...previous, theme: "dark" }));
  flush();
  expect(dark.getAttribute("aria-pressed")).toBe("true");
});

it("commits a trimmed terminal font on blur and displays a rejected Rust patch", async () => {
  topic.read = () =>
    ({
      ...defaults,
      revision: 0,
      schemaVersion: 1,
    }) as SettingsSnapshot_Serialize;
  vi.mocked(commands.settingsUpdate).mockRejectedValueOnce({
    terminalFontFamily: "Invalid font family",
  });
  const view = render(() => (
    <SettingsProvider>
      <GeneralSection />
    </SettingsProvider>
  ));
  const font = view.getByRole<HTMLInputElement>("textbox", {
    name: "Font family",
  });
  font.focus();
  fireEvent.input(font, { target: { value: "  Example Mono " } });
  expect(commands.settingsUpdate).not.toHaveBeenCalled();
  font.blur();
  expect(commands.settingsUpdate).toHaveBeenCalledExactlyOnceWith(
    { terminalFontFamily: "Example Mono" },
    null,
  );
  await vi.waitFor(() =>
    expect(toast.error).toHaveBeenCalledWith(
      "terminalFontFamily: Invalid font family",
    ),
  );
  expect(font.value).toBe("");
});

it("keeps the selection while saving and restores it if Rust rejects the change", async () => {
  topic.read = () =>
    ({
      ...defaults,
      revision: 0,
      schemaVersion: 1,
    }) as SettingsSnapshot_Serialize;
  let reject!: (error: Error) => void;
  vi.mocked(commands.settingsUpdate).mockImplementationOnce(
    () =>
      new Promise((_resolve, fail) => {
        reject = fail;
      }),
  );
  const view = render(() => (
    <SettingsProvider>
      <GeneralSection />
    </SettingsProvider>
  ));
  const select = view.getByRole("button", { name: /Terminal renderer/ });
  expect(select.textContent).toBe("Automatic");
  fireEvent.keyDown(select, { key: "Enter" });
  fireEvent.click(await screen.findByRole("option", { name: "WebGL" }));
  await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
  flush();
  expect(select.textContent).toBe("WebGL");
  reject(new Error("Could not save renderer"));
  await vi.waitFor(() => expect(select.textContent).toBe("Automatic"));
});

it("renders the terminal paste toggle", async () => {
  const [prefs] = createSignal({
    ...defaults,
    revision: 0,
    schemaVersion: 1,
  } as SettingsSnapshot_Serialize);
  topic.read = prefs;
  const view = render(() => (
    <SettingsProvider>
      <GeneralSection />
    </SettingsProvider>
  ));
  const toggle = await vi.waitFor(() =>
    view.getByRole("switch", {
      name: /Paste into the terminal without a prompt/,
    }),
  );
  expect(toggle).toBeTruthy();
  fireEvent.click(toggle);
  await vi.waitFor(() => expect(commands.settingsUpdate).toHaveBeenCalled());
});

it("shows launch at login as a plain value in a browser and calls no autostart plugin", async () => {
  const autostart = await import("@tauri-apps/plugin-autostart");
  setRemoteContext({
    session: { id: "browser", label: "remote" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  const [prefs] = createSignal({
    ...defaults,
    revision: 0,
    schemaVersion: 1,
    autostart: true,
  } as SettingsSnapshot_Serialize);
  topic.read = prefs;
  const view = render(() => (
    <SettingsProvider>
      <GeneralSection />
    </SettingsProvider>
  ));
  const row = (await view.findByText("Launch at login")).parentElement
    ?.parentElement;
  expect(row?.lastElementChild?.textContent).toBe("On");
  expect(view.queryByRole("switch", { name: "Launch at login" })).toBeNull();
  expect(
    view.getByText(
      "Set this in the Tyller window; a headless host starts from its service.",
    ),
  ).toBeTruthy();
  await vi.waitFor(() => expect(commands.ptyListShells).toHaveBeenCalled());
  expect(autostart.isEnabled).not.toHaveBeenCalled();
  expect(autostart.enable).not.toHaveBeenCalled();
  expect(autostart.disable).not.toHaveBeenCalled();
  expect(commands.settingsUpdate).not.toHaveBeenCalled();
});

it.each(["desktop", "browser"])(
  "updates worker approval and cleanup preferences on %s",
  async (mode) => {
    if (mode === "browser") {
      setRemoteContext({
        session: { id: "browser", label: "remote" },
        grant: { input: true, tabs: true, app: true },
        documentNonce: "a".repeat(32),
      });
    }
    topic.read = () =>
      ({
        ...defaults,
        revision: 0,
        schemaVersion: 1,
      }) as SettingsSnapshot_Serialize;
    const view = render(() => (
      <SettingsProvider>
        <GeneralSection />
      </SettingsProvider>
    ));
    const approval = await view.findByRole("switch", {
      name: "Auto-approve worker requests",
      checked: false,
    });
    fireEvent.click(approval);
    expect(commands.settingsUpdate).toHaveBeenCalledWith(
      { autoApproveWorkerRequests: true },
      null,
    );
    const toggle = await view.findByRole("switch", {
      name: "Remove finished worker worktrees automatically",
      checked: true,
    });
    fireEvent.click(toggle);
    expect(commands.settingsUpdate).toHaveBeenCalledWith(
      { autoRemoveWorkerWorktrees: false },
      null,
    );
  },
);
