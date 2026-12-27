import { commands } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import {
  agentSettings,
  DEFAULT_AGENT_SETTINGS as EMPTY_SETTINGS,
  saveAgentSettings,
} from "@/features/agents";
import {
  hostBuiltins,
  hostDefaults,
} from "@/features/agents/tests/hostAgents";
import { AgentLauncher } from "@/features/tabs/AgentLauncher";
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("@/core/commands", () => ({
  commands: {
    settingsUpdate: vi.fn().mockResolvedValue(0),
    workspaceCommand: vi.fn().mockResolvedValue(44),
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(true),
}));

// Nothing published: the store shows what this test saved.
vi.mock("@/core/state", () => ({ useTopic: () => ({}) }));

const DEFAULT_AGENT_LAUNCH_COMMANDS = hostDefaults.agentLaunchCommands;
const DEFAULT_AGENT_SETTINGS = { ...EMPTY_SETTINGS, builtins: hostBuiltins };

beforeEach(() => {
  saveAgentSettings(DEFAULT_AGENT_SETTINGS);
});

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.clearAllMocks();
});

it("lists the enabled CLI agents, prevents invalid input, saves edits to the profile, and creates the group", async () => {
  saveAgentSettings({
    ...DEFAULT_AGENT_SETTINGS,
    overrides: {
      codex: { command: "codex --profile dev" },
      grok: { enabled: false },
    },
  });
  const onLaunched = vi.fn();
  const onBack = vi.fn();
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      cwd="/work"
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onLaunched={onLaunched}
      onBack={onBack}
    />
  ));
  for (const name of ["Claude", "Codex", "Antigravity", "Pi", "OpenCode", "Freebuff"]) {
    expect(ui.getByRole("button", { name })).toBeDefined();
  }
  // Turned off in Settings > CLI Agents.
  expect(ui.queryByRole("button", { name: "Grok" })).toBeNull();
  expect(
    ui.getByRole("button", { name: "1 instance" }).getAttribute("aria-pressed"),
  ).toBe("true");
  fireEvent.click(ui.getByRole("button", { name: "Codex" }));
  fireEvent.click(ui.getByRole("button", { name: "4 instances" }));
  flush();
  const input = ui.getByRole("textbox", {
    name: "Start command",
  }) as HTMLInputElement;
  expect(input.value).toBe("codex --profile dev");
  fireEvent.input(input, { target: { value: " " } });
  flush();
  expect(
    (ui.getByRole("button", { name: "Launch 4 agents" }) as HTMLButtonElement)
      .disabled,
  ).toBe(true);
  expect(input.getAttribute("aria-invalid")).toBe("true");
  expect(commands.workspaceCommand).not.toHaveBeenCalled();

  fireEvent.input(input, { target: { value: " codex --profile local " } });
  flush();
  fireEvent.submit(input.form as HTMLFormElement);
  await waitFor(() => expect(onLaunched).toHaveBeenCalledOnce());
  expect(onLaunched).toHaveBeenCalledExactlyOnceWith(
    44,
    {
      agent: "codex",
      command: "codex --profile local",
      instances: 4,
      hooks: true,
    },
    "a",
  );
  expect(agentSettings().overrides.codex?.command).toBe(
    "codex --profile local",
  );
  expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({
    kind: "openTab",
    spaceId: "a",
    activate: true,
    tab: { kind: "agentGroup", title: "Codex × 4", instances: 4, cwd: "/work" },
  });
  fireEvent.click(ui.getByRole("button", { name: "Back to new tab menu" }));
  expect(onBack).toHaveBeenCalledOnce();
});

it("waits for Rust settings before enabling controls, and resets a changed command", async () => {
  saveAgentSettings({
    ...DEFAULT_AGENT_SETTINGS,
    overrides: { claude: { command: "my-claude" } },
  });
  const [prefs, setPrefs] =
    createSignal<typeof DEFAULT_AGENT_LAUNCH_COMMANDS>();
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      commands={prefs()}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
    />
  ));
  const input = ui.getByRole("textbox") as HTMLInputElement;
  expect(input.disabled).toBe(true);
  setPrefs({ ...DEFAULT_AGENT_LAUNCH_COMMANDS });
  flush();
  expect(input.disabled).toBe(false);
  expect(input.value).toBe("my-claude");
  fireEvent.click(ui.getByRole("button", { name: "Reset" }));
  flush();
  expect(input.value).toBe("claude");
  // Back to the built-in command: the override is dropped.
  expect(agentSettings().overrides.claude?.command).toBeUndefined();
});

it("keeps a command for one workspace and resets back to the agent's own", () => {
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "wsl", distro: "Debian" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
    />
  ));
  const input = ui.getByRole("textbox") as HTMLInputElement;
  fireEvent.input(input, { target: { value: "claude --wsl" } });
  flush();
  fireEvent.click(ui.getByRole("button", { name: "Set for WSL: Debian only" }));
  flush();
  expect(
    agentSettings().overrides.claude?.workspaceCommands?.["wsl:Debian"],
  ).toBe("claude --wsl");
  expect(ui.getByText(/Set for WSL: Debian only\. Reset goes back to claude\./)).toBeDefined();
  fireEvent.click(ui.getByRole("button", { name: "Reset" }));
  flush();
  expect(
    agentSettings().overrides.claude?.workspaceCommands?.["wsl:Debian"],
  ).toBeUndefined();
  expect(input.value).toBe("claude");
});

/** A press as the browser does it: the field loses focus unless the button refuses it. */
function press(button: HTMLElement, field: HTMLElement) {
  if (fireEvent.mouseDown(button)) fireEvent.blur(field);
  flush();
  fireEvent.mouseUp(button);
  fireEvent.click(button);
}

it("keeps a workspace-only command when Set for only is clicked after a blur on the desktop", () => {
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "ssh", host: "box" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
    />
  ));
  const input = ui.getByRole("textbox") as HTMLInputElement;
  const keep = ui.getByRole("button", { name: "Set for SSH: box only" });
  fireEvent.input(input, { target: { value: "claude --box" } });
  flush();
  press(keep, input);
  flush();
  expect(
    agentSettings().overrides.claude?.workspaceCommands?.["ssh:box"],
  ).toBe("claude --box");
  expect(agentSettings().overrides.claude?.command).toBeUndefined();
  // Reset returns to the agent's own command.
  fireEvent.click(ui.getByRole("button", { name: "Reset" }));
  flush();
  expect(input.value).toBe("claude");
});

it("keeps a workspace-only command by touch and keyboard activation", () => {
  const touchUi = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "ssh", host: "box" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
    />
  ));
  const touchInput = touchUi.getByRole("textbox") as HTMLInputElement;
  const touchKeep = touchUi.getByRole("button", {
    name: "Set for SSH: box only",
  });
  fireEvent.input(touchInput, { target: { value: "claude --touch" } });
  flush();
  fireEvent.touchStart(touchKeep);
  fireEvent.touchEnd(touchKeep);
  press(touchKeep, touchInput);
  flush();
  expect(
    agentSettings().overrides.claude?.workspaceCommands?.["ssh:box"],
  ).toBe("claude --touch");
  expect(agentSettings().overrides.claude?.command).toBeUndefined();
  cleanup();

  saveAgentSettings(DEFAULT_AGENT_SETTINGS);
  const keysUi = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "ssh", host: "box" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
    />
  ));
  const keysInput = keysUi.getByRole("textbox") as HTMLInputElement;
  const keysKeep = keysUi.getByRole("button", {
    name: "Set for SSH: box only",
  });
  fireEvent.input(keysInput, { target: { value: "claude --keys" } });
  flush();
  // Tab moves focus to the button: WebKit still reports it as relatedTarget.
  fireEvent.blur(keysInput, { relatedTarget: keysKeep });
  fireEvent.click(keysKeep);
  flush();
  expect(
    agentSettings().overrides.claude?.workspaceCommands?.["ssh:box"],
  ).toBe("claude --keys");
  expect(agentSettings().overrides.claude?.command).toBeUndefined();
});

it("keeps a workspace-only command after a blur on a full-access /app/ device", () => {
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "ssh", host: "box" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
      onRemoteLaunch={vi.fn()}
    />
  ));
  flush();
  const input = ui.getByRole("textbox") as HTMLInputElement;
  const keep = ui.getByRole("button", { name: "Set for SSH: box only" });
  fireEvent.input(input, { target: { value: "claude --remote" } });
  flush();
  press(keep, input);
  flush();
  expect(
    agentSettings().overrides.claude?.workspaceCommands?.["ssh:box"],
  ).toBe("claude --remote");
  expect(agentSettings().overrides.claude?.command).toBeUndefined();
});

it("still saves the agent's own command on a plain blur", () => {
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "ssh", host: "box" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
    />
  ));
  const input = ui.getByRole("textbox") as HTMLInputElement;
  fireEvent.input(input, { target: { value: "claude --personal" } });
  flush();
  fireEvent.blur(input);
  flush();
  expect(agentSettings().overrides.claude?.command).toBe("claude --personal");
  expect(agentSettings().overrides.claude?.workspaceCommands).toBeUndefined();
});

it("Manage agents button calls onManageAgents", () => {
  const onManage = vi.fn();
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
      onManageAgents={onManage}
    />
  ));
  fireEvent.click(ui.getByText(/Manage agents/));
  expect(onManage).toHaveBeenCalled();
});

it("starts the host's command in /app/ without letting a device without full access change it", () => {
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: false, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  const onRemoteLaunch = vi.fn();
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
      onRemoteLaunch={onRemoteLaunch}
    />
  ));
  flush();
  const input = ui.getByRole("textbox") as HTMLInputElement;
  expect(input.readOnly).toBe(true);
  expect(ui.queryByText(/Set for this computer only/)).toBeNull();
  expect(ui.getByText("This device needs full access to change commands.")).toBeDefined();
  fireEvent.submit(input.form as HTMLFormElement);
  expect(onRemoteLaunch).toHaveBeenCalledExactlyOnceWith(
    "Claude",
    expect.objectContaining({ command: "claude", instances: 1 }),
  );
});

it("offers Let this terminal coordinate workers only for one instance of a local Space and an unchanged command", async () => {
  const startWorkers = vi.fn().mockResolvedValue(undefined);
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "local" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
      onStartWorkers={startWorkers}
      canStartWorkers
    />
  ));
  const box = () => ui.queryByRole("checkbox", { name: "Let this terminal coordinate workers" });
  expect((box() as HTMLInputElement).checked).toBe(false);
  fireEvent.click(ui.getByRole("button", { name: "2 instances" }));
  flush();
  expect(box()).toBeNull();
  fireEvent.click(ui.getByRole("button", { name: "1 instance" }));
  flush();
  const input = ui.getByRole("textbox") as HTMLInputElement;
  fireEvent.input(input, { target: { value: "claude --mine" } });
  flush();
  expect(box()).toBeNull();
  fireEvent.click(ui.getByRole("button", { name: "Reset" }));
  flush();
  expect(box()).toBeTruthy();
  fireEvent.click(box()!);
  flush();
  fireEvent.submit(input.form as HTMLFormElement);
  await waitFor(() => expect(startWorkers).toHaveBeenCalledOnce());
  expect(startWorkers).toHaveBeenCalledExactlyOnceWith("claude", "claude");
  expect(commands.workspaceCommand).not.toHaveBeenCalled();
  cleanup();

  const ssh = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "ssh", host: "box" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
      onStartWorkers={vi.fn()}
      canStartWorkers
    />
  ));
  expect(ssh.queryByRole("checkbox", { name: "Let this terminal coordinate workers" })).toBeNull();
  cleanup();

  const limited = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "local" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
      onStartWorkers={vi.fn()}
      canStartWorkers={false}
    />
  ));
  expect(limited.queryByRole("checkbox", { name: "Let this terminal coordinate workers" })).toBeNull();
});

it("starts one coordinator when Let this terminal coordinate workers is chosen and shows a failure", async () => {
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  const startWorkers = vi
    .fn()
    .mockRejectedValueOnce(new Error("no approve right"))
    .mockResolvedValue(undefined);
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      env={{ kind: "local" }}
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
      onRemoteLaunch={vi.fn()}
      onStartWorkers={startWorkers}
      canStartWorkers
    />
  ));
  flush();
  fireEvent.click(ui.getByRole("checkbox", { name: "Let this terminal coordinate workers" }));
  flush();
  const input = ui.getByRole("textbox") as HTMLInputElement;
  fireEvent.submit(input.form as HTMLFormElement);
  expect((await ui.findByRole("alert")).textContent).toContain("no approve right");
  fireEvent.submit(input.form as HTMLFormElement);
  await waitFor(() => expect(startWorkers).toHaveBeenCalledTimes(2));
  expect(startWorkers).toHaveBeenLastCalledWith("claude", "claude");
});

it("lets a full-access /app/ device edit and save the command and passes it to the host", async () => {
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  const onRemoteLaunch = vi.fn();
  const ui = render(() => (
    <AgentLauncher
      spaceId="a"
      commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
      onBack={vi.fn()}
      onLaunched={vi.fn()}
      onRemoteLaunch={onRemoteLaunch}
    />
  ));
  flush();
  const input = ui.getByRole("textbox") as HTMLInputElement;
  expect(input.readOnly).toBe(false);
  expect(ui.getByText(/Aliases and flags are supported/)).toBeDefined();
  expect(ui.getByRole("button", { name: /Set for this computer only/ })).toBeDefined();
  fireEvent.input(input, { target: { value: "claude --remote" } });
  flush();
  expect(
    (ui.getByRole("button", { name: "Reset" }) as HTMLButtonElement).disabled,
  ).toBe(false);
  vi.mocked(commands.settingsUpdate).mockClear();
  fireEvent.submit(input.form as HTMLFormElement);
  await waitFor(() =>
    expect(vi.mocked(commands.settingsUpdate)).toHaveBeenCalledOnce(),
  );
  expect(
    vi.mocked(commands.settingsUpdate).mock.calls[0]?.[0].cliAgents?.stored
      ?.overrides,
  ).toEqual({ claude: { command: "claude --remote" } });
  expect(onRemoteLaunch).toHaveBeenCalledExactlyOnceWith(
    "Claude",
    expect.objectContaining({ command: "claude --remote", instances: 1 }),
  );
});

it("offers Install for a missing agent only where Tyller can install it", async () => {
  const { invoke } = await import("@tauri-apps/api/core");
  vi.useFakeTimers({ toFake: ["Date"], now: Date.now() + 60_000 });
  vi.mocked(invoke).mockImplementation(async (name, args) =>
    name === "agent_command_available"
      ? (args as { command: string }).command === "npm"
      : false,
  );
  try {
    for (const env of [
      { kind: "local" as const },
      { kind: "wsl" as const, distro: "Ubuntu" },
    ]) {
      const ui = render(() => (
        <AgentLauncher
          spaceId="a"
          cwd="/work"
          env={env}
          commands={DEFAULT_AGENT_LAUNCH_COMMANDS}
          onLaunched={vi.fn()}
          onBack={vi.fn()}
        />
      ));
      await ui.findByText(/Not found on PATH/);
      if (env.kind === "local")
        await ui.findByRole("button", { name: "Install Claude" });
      else expect(ui.queryByRole("button", { name: /^Install / })).toBeNull();
      cleanup();
    }
  } finally {
    vi.mocked(invoke).mockResolvedValue(true);
    vi.useRealTimers();
  }
});
