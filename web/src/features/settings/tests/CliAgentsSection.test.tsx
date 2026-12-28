import { hostBuiltins, hostDefaults } from "@/features/agents/tests/hostAgents";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { CliAgentsSection } from "../CliAgentsSection";
import { narrowPage } from "./narrow";

const bridge = vi.hoisted(() => ({
  remote: false,
  grant: null as null | { input: boolean; tabs: boolean; app: boolean },
  update: vi.fn(),
  read: (): unknown => undefined,
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: vi.fn(async () => true),
}));
vi.mock("@/core/commands", () => ({
  commands: {
    settingsUpdate: bridge.update,
    agentLaunchPreview: vi.fn(async (_id: string, command: string, args: string) =>
      [command, command, args === "--sandbox read-only"]),
    wslListDistros: async () => [],
    remoteSshHosts: async () => [],
  },
}));
vi.mock("@/core/remoteWorkspace", () => ({
  isRemoteWorkspace: () => bridge.remote,
  hasFullAccess: () =>
    bridge.grant?.input === true &&
    bridge.grant?.tabs === true &&
    bridge.grant?.app === true,
  getRemoteContext: () =>
    bridge.remote
      ? {
          session: { id: "s1", label: "remote-1" },
          grant: bridge.grant ?? { input: false, tabs: false, app: false },
          documentNonce: "x".repeat(32),
        }
      : null,
}));
vi.mock("@/core/state", () => ({
  useTopic: () => ({
    get value() {
      return bridge.read();
    },
  }),
}));

// Loaded on first use; a cold import can outlast the query's wait.
beforeAll(async () => {
  await import("@/ui/dialog-surface");
  await import("@/ui/select-surface");
  await import("@/ui/menu-surface");
});

// The store outlives a test, so revisions keep rising across them.
let revision = 0;
beforeEach(() => {
  const [value, publish] = createSignal({
    ...hostDefaults,
    revision: ++revision,
  });
  bridge.read = value;
  bridge.update.mockImplementation(async ({ cliAgents }) => {
    publish({
      ...value(),
      revision: ++revision,
      cliAgents: { builtins: hostBuiltins, stored: cliAgents.stored },
    });
    return revision;
  });
});
afterEach(() => {
  cleanup();
  bridge.remote = false;
  bridge.grant = null;
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

function open() {
  const view = render(() => <CliAgentsSection />);
  flush();
  return view;
}
const type = (input: HTMLElement, value: string) => {
  fireEvent.input(input, { target: { value } });
  flush();
};
/** A closed dialog's exit clone stays in the DOM, inert and aria-hidden. */
const dialogField = (placeholder: string) => {
  const field = (
    screen.getAllByPlaceholderText(placeholder) as HTMLInputElement[]
  ).find((input) => !input.closest('[aria-hidden="true"]'));
  if (!field) throw new Error(`No dialog field for ${placeholder}`);
  return field;
};

it("lists Freebuff and saves how an agent gets its task and model", async () => {
  const view = open();
  expect(view.getByText("Freebuff")).toBeDefined();
  // Antigravity takes its task after an option, so both fields are shown.
  fireEvent.click(view.getAllByRole("button", { name: "Edit" })[2]);
  flush();
  const task = (await screen.findByRole("textbox", {
    name: "Task option",
  })) as HTMLInputElement;
  expect(
    screen.getByText(/do not put passwords or keys in them/),
  ).toBeDefined();
  const model = screen.getByRole("textbox", {
    name: "Model option",
  }) as HTMLInputElement;
  expect([task.value, model.value]).toEqual([
    "--prompt-interactive",
    "--model",
  ]);
  const save = screen.getByRole("button", {
    name: "Save",
  }) as HTMLButtonElement;
  type(task, "--prompt; ls");
  expect(save.disabled).toBe(true);
  type(task, "--task");
  type(model, "");
  expect(save.disabled).toBe(false);
  fireEvent.click(save);
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledOnce());
  expect(bridge.update.mock.calls[0][0].cliAgents.stored.overrides).toEqual({
    antigravity: { brief: { kind: "flag", flag: "--task" }, modelFlag: null },
  });
});

const fourChoices = [
  "Automatic: Tyller types it in",
  "With the start command",
  "After an option",
  "By hand",
];
const helpFor = (choice: string) =>
  ({
    automatic:
      "Tyller pastes the task once the agent is ready, and presses Enter only when it sees the text.",
    argument: "Most reliable. The task is added to the end of the command.",
    flag: "Most reliable. For agents that take the task after an option such as --prompt.",
    manual: "Tyller shows the task; you paste it and press Enter.",
  })[choice];

const briefTrigger = () =>
  screen.getByRole("button", {
    name: /How the task is given/,
  }) as HTMLButtonElement;

const briefLabel = () =>
  briefTrigger().querySelector('[data-slot="select-value"]')?.textContent;

const openBrief = async () => {
  fireEvent.click(briefTrigger());
  flush();
  await vi.dynamicImportSettled();
  flush();
  return screen.findByRole("listbox", { name: "How the task is given" });
};

const closeBrief = async () => {
  const listbox = screen.queryByRole("listbox");
  if (!listbox) return;
  fireEvent.keyDown(listbox, { key: "Escape" });
  await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
};

const chooseBrief = async (label: string) => {
  await openBrief();
  const option = await screen.findByRole("option", { name: label });
  fireEvent.keyDown(option, { key: "Enter" });
  await vi.waitFor(() => expect(briefLabel()).toBe(label));
  await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
  flush();
};

it("offers four ways, ties help to the select, and keeps the option field", async () => {
  const view = open();
  fireEvent.click(view.getAllByRole("button", { name: "Edit" })[0]);
  flush();
  expect(briefLabel()).toBe("With the start command");
  const helpId = briefTrigger().getAttribute("aria-describedby")!;
  expect(document.getElementById(helpId)?.textContent).toBe(
    helpFor("argument"),
  );
  await openBrief();
  expect(
    screen.getAllByRole("option").map((option) => option.textContent),
  ).toEqual(fourChoices);
  await closeBrief();
  await chooseBrief("By hand");
  expect(document.getElementById(helpId)?.textContent).toBe(helpFor("manual"));
  await chooseBrief("After an option");
  expect(document.getElementById(helpId)?.textContent).toBe(helpFor("flag"));
  expect(
    (screen.getByRole("textbox", { name: "Task option" }) as HTMLInputElement)
      .value,
  ).toBe("--prompt");
  await chooseBrief("Automatic: Tyller types it in");
  expect(document.getElementById(helpId)?.textContent).toBe(
    helpFor("automatic"),
  );
});

it("previews inherited modes for a new custom agent and warns only on Automatic", async () => {
  const { commands } = await import("@/core/commands");
  const view = open();
  fireEvent.click(view.getByRole("button", { name: /Add agent/ }));
  flush();
  const dialog = within(await screen.findByRole("dialog"));
  expect(dialog.queryByRole("button", { name: /Agents you open|Workers/ })).toBeNull();
  vi.mocked(commands.agentLaunchPreview).mockResolvedValueOnce(["opencode", "opencode --auto", false]);
  type(dialogField("e.g. aider --model sonnet"), "opencode");
  await dialog.findByText("opencode --auto");
  expect(commands.agentLaunchPreview).toHaveBeenCalledWith(
    expect.stringMatching(/^custom-/), "opencode", "", "local", "full", "full",
  );
  expect(briefLabel()).toBe("Automatic: Tyller types it in");
  const warning =
    "Do not use this for Freebuff, also not through another command: your account may be blocked.";
  expect(screen.getByText(warning)).toBeDefined();
  type(dialogField("e.g. Aider"), "Aider");
  type(dialogField("e.g. aider --model sonnet"), "aider");
  await chooseBrief("By hand");
  expect(screen.queryByText(warning)).toBeNull();
  await chooseBrief("Automatic: Tyller types it in");
  expect(screen.getByText(warning)).toBeDefined();
  fireEvent.click(
    screen
      .getAllByRole("button", { name: "Add" })
      .find((button) => button.getAttribute("type") === "submit")!,
  );
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledOnce());
  expect(
    bridge.update.mock.calls[0][0].cliAgents.stored.custom[0],
  ).toMatchObject({
    label: "Aider",
    command: "aider",
    brief: { kind: "manual", auto: true },
  });
});

it("saves After an option from the same field", async () => {
  const view = open();
  fireEvent.click(view.getByRole("button", { name: /Add agent/ }));
  flush();
  type(dialogField("e.g. Aider"), "Aider");
  type(dialogField("e.g. aider --model sonnet"), "aider");
  await chooseBrief("After an option");
  type(screen.getByRole("textbox", { name: "Task option" }), "--task");
  fireEvent.click(
    screen
      .getAllByRole("button", { name: "Add" })
      .find((button) => button.getAttribute("type") === "submit")!,
  );
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledOnce());
  expect(
    bridge.update.mock.calls[0][0].cliAgents.stored.custom[0],
  ).toMatchObject({
    brief: { kind: "flag", flag: "--task" },
  });
});

const pasteNote =
  "You paste the task yourself: Freebuff takes no task from other programs and may block your account.";

it.each([false, true])(
  "offers no task choice for Freebuff, whatever is stored (/app/: %s)",
  async (remote) => {
    bridge.remote = remote;
    bridge.grant = { input: true, tabs: true, app: true };
    const builtins = hostBuiltins.map((b) =>
      b.id === "freebuff" ? { ...b, command: "freebuff-auth run auto" } : b,
    );
    const stored = {
      overrides: { freebuff: { brief: { kind: "argument" } } },
      custom: [],
      order: [],
    };
    bridge.read = () => ({
      ...hostDefaults,
      revision: ++revision,
      cliAgents: { builtins, stored },
    });
    const view = open();
    const row = view.getByText("Freebuff").closest("li")!;
    expect(within(row).getByText("freebuff-auth run auto")).toBeDefined();
    fireEvent.click(within(row).getByRole("button", { name: "Edit" }));
    flush();
    expect(screen.getAllByText(pasteNote).length).toBeGreaterThan(0);
    expect(
      screen.queryByRole("button", { name: /How the task is given/ }),
    ).toBeNull();
    expect(screen.queryByRole("textbox", { name: "Model option" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledOnce());
    expect(bridge.update.mock.calls[0][0].cliAgents.stored.overrides).toEqual(
      {},
    );
  },
);

it("treats an added agent that starts Freebuff as Freebuff", async () => {
  const view = open();
  fireEvent.click(view.getByRole("button", { name: /Add agent/ }));
  flush();
  type(dialogField("e.g. Aider"), "Mine");
  await chooseBrief("After an option");
  type(screen.getByRole("textbox", { name: "Task option" }), "not an option");
  type(
    dialogField("e.g. aider --model sonnet"),
    "env A=1 freebuff-auth run auto",
  );
  expect(screen.getAllByText(pasteNote).length).toBeGreaterThan(0);
  expect(screen.queryByRole("textbox", { name: "Task option" })).toBeNull();
  fireEvent.click(
    screen
      .getAllByRole("button", { name: "Add" })
      .find((button) => button.getAttribute("type") === "submit")!,
  );
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledOnce());
  expect(
    bridge.update.mock.calls[0][0].cliAgents.stored.custom[0],
  ).toMatchObject({ brief: { kind: "manual" }, modelFlag: null });
});

it("keeps Claude's own choices when only a workspace command starts Freebuff", async () => {
  const workspaceCommands = { "ssh:box": "freebuff" };
  const stored = {
    overrides: { claude: { workspaceCommands } },
    custom: [],
    order: [],
  };
  bridge.read = () => ({
    ...hostDefaults,
    revision: ++revision,
    cliAgents: { builtins: hostBuiltins, stored },
  });
  const view = open();
  fireEvent.click(view.getAllByRole("button", { name: "Edit" })[0]);
  flush();
  expect(briefLabel()).toBe("With the start command");
  expect(
    screen.getAllByText(/Where a workspace command starts Freebuff/).length,
  ).toBeGreaterThan(0);
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledOnce());
  expect(bridge.update.mock.calls[0][0].cliAgents.stored.overrides).toEqual({
    claude: { workspaceCommands },
  });
});

it("offers no changes in /app/ without full access", () => {
  bridge.remote = true;
  bridge.grant = { input: false, tabs: true, app: true };
  const view = open();
  expect(view.getByRole("note").textContent).toContain(
    "This device needs full access to change agents. Set it on the computer running Tyller.",
  );
  expect(view.getAllByText(/^(On|Off)$/)).toHaveLength(hostBuiltins.length + 1);
  expect(view.queryByRole("button")).toBeNull();
  expect(view.queryByRole("switch")).toBeNull();
});

it("lets a full-access /app/ device add, edit, toggle and reset agents", async () => {
  bridge.remote = true;
  bridge.grant = { input: true, tabs: true, app: true };
  const view = open();
  expect(view.queryByRole("note")).toBeNull();

  // Add an agent.
  fireEvent.click(view.getByRole("button", { name: /Add agent/ }));
  flush();
  type(dialogField("e.g. Aider"), "Aider");
  type(dialogField("e.g. aider --model sonnet"), "aider");
  fireEvent.click(
    screen
      .getAllByRole("button", { name: "Add" })
      .find((button) => button.getAttribute("type") === "submit")!,
  );
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledTimes(1));
  expect(
    bridge.update.mock.calls[0][0].cliAgents.stored.custom[0],
  ).toMatchObject({ label: "Aider", command: "aider" });
  flush();

  // Edit a built-in's command.
  fireEvent.click(view.getAllByRole("button", { name: "Edit" })[0]);
  flush();
  type(dialogField("e.g. aider --model sonnet"), "claude --deep");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledTimes(2));
  expect(
    bridge.update.mock.calls[1][0].cliAgents.stored.overrides.claude,
  ).toMatchObject({ command: "claude --deep" });
  flush();

  // Toggle it off.
  fireEvent.click(view.getAllByRole("switch")[0]);
  flush();
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledTimes(3));
  expect(
    bridge.update.mock.calls[2][0].cliAgents.stored.overrides.claude,
  ).toMatchObject({ command: "claude --deep", enabled: false });
  flush();

  // Reset it back to the built-in command.
  fireEvent.click(view.getByRole("button", { name: "Reset to claude" }));
  await vi.waitFor(() => expect(bridge.update).toHaveBeenCalledTimes(4));
  expect(
    bridge.update.mock.calls[3][0].cliAgents.stored.overrides.claude,
  ).toBeUndefined();
});

it("shows both defaults, saves an override and identifies explicit permissions", async () => {
  const view = open();
  expect(view.getByRole("button", { name: /Agents you open/ }).textContent).toContain("Full access");
  expect(view.getByRole("button", { name: /Workers/ }).textContent).toContain("Full access");
  fireEvent.click(view.getAllByRole("button", { name: "Edit" })[1]);
  flush();
  const dialog = within(await screen.findByRole("dialog"));
  fireEvent.click(dialog.getByRole("button", { name: /Agents you open/ }));
  flush();
  await vi.dynamicImportSettled();
  flush();
  fireEvent.keyDown(await screen.findByRole("option", { name: "Auto" }), { key: "Enter" });
  await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
  type(dialog.getByRole("textbox", { name: "Arguments" }), "--sandbox read-only");
  await dialog.findByText("Set by your arguments");
  fireEvent.click(dialog.getByRole("button", { name: "Save" }));
  flush();
  await vi.waitFor(() => expect(bridge.update.mock.calls.at(-1)?.[0].cliAgents.stored.overrides.codex)
    .toMatchObject({ interactive: "auto", arguments: "--sandbox read-only" }));
});

it("keeps the switch in the row and the rest in one menu at phone width", async () => {
  narrowPage();
  const view = open();
  expect(view.queryByRole("button", { name: "Move up" })).toBeNull();
  expect(
    view.getByRole("switch", { name: "Show Codex in the launcher" }),
  ).toBeDefined();
  fireEvent.click(view.getByRole("button", { name: "More for Codex" }));
  flush();
  await screen.findByRole("menuitem", { name: "Move up" });
  expect(
    screen.getAllByRole("menuitem").map((item) => item.textContent),
  ).toEqual(["Move up", "Move down", "Edit", "Reset to codex"]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Edit" }));
  flush();
  expect(
    await screen.findByRole("dialog", { name: "Edit Codex" }),
  ).toBeDefined();
});

it("offers Install on the row of a missing agent, not to a read-only device", async () => {
  const { invoke } = await import("@tauri-apps/api/core");
  vi.useFakeTimers({ toFake: ["Date"], now: Date.now() + 60_000 });
  vi.mocked(invoke).mockImplementation(async (name, args) =>
    name === "agent_command_available"
      ? !["kilo", "grok"].includes((args as { command: string }).command)
      : false,
  );
  try {
    const view = open();
    await view.findByRole("button", { name: "Install Kilo Code" });
    expect(view.getAllByText("not found")).toHaveLength(2);
    expect(view.getAllByRole("button", { name: /^Install / })).toHaveLength(1);
    cleanup();
    bridge.remote = true;
    bridge.grant = { input: true, tabs: true, app: false };
    const limited = open();
    expect(await limited.findAllByText("not found")).toHaveLength(2);
    expect(limited.queryByRole("button", { name: /^Install / })).toBeNull();
  } finally {
    vi.mocked(invoke).mockImplementation(async () => true);
    vi.useRealTimers();
  }
});

it("shows host updates at phone width and rechecks after a terminal update", async () => {
  narrowPage();
  const { invoke } = await import("@tauri-apps/api/core");
  let updated = false;
  vi.mocked(invoke).mockImplementation(async (name, args) => {
    if (name === "agent_install") updated = true;
    if (name === "agent_version") return (args as { agent: string }).agent === "codex"
      ? { installed: updated ? "1.1.0" : "1.0.0", update: updated ? null : "1.1.0", command: "npm install -g @openai/codex@latest" }
      : { installed: "2.0.0", update: null, command: null };
    return name === "agent_command_available";
  });
  try {
    const view = open();
    const update = await view.findByRole("button", { name: "Update Codex to 1.1.0" });
    expect(view.getByText("1.0.0")).toBeDefined();
    expect(view.getAllByText(/^Update to /)).toHaveLength(1);
    fireEvent.click(update);
    await view.findByText("1.1.0");
    expect(invoke).toHaveBeenCalledWith("agent_install", { agent: "codex", update: true });
    expect(view.queryByText(/^Update to /)).toBeNull();
    fireEvent.click(view.getByRole("switch", { name: "Check for updates daily" }));
    await vi.waitFor(() => expect(bridge.update.mock.calls.at(-1)?.[0].cliAgents.stored.disableDailyChecks).toBe(true));
  } finally {
    vi.mocked(invoke).mockImplementation(async () => true);
  }
});
