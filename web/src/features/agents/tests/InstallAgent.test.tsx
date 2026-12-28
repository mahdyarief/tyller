import { saveAgentSettings } from "@/features/agents";
import { DEFAULT_AGENT_SETTINGS } from "@/features/agents/lib/profiles";
import { hostBuiltins } from "@/features/agents/tests/hostAgents";
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { invoke } from "@tauri-apps/api/core";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { InstallAgent } from "../InstallAgent";

const host = vi.hoisted(() => ({
  npm: true,
  found: false,
  running: false,
  refuse: null as null | { code: string; message: string },
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (name: string, args: { command?: string }) => {
    if (name === "agent_installing") return host.running;
    if (name === "agent_command_available")
      return args.command === "npm" ? host.npm : host.found;
    if (host.refuse) throw host.refuse;
    host.running = true;
    return null;
  }),
}));
vi.mock("@/core/commands", () => ({
  commands: { settingsUpdate: vi.fn().mockResolvedValue(0) },
}));
vi.mock("@/core/state", () => ({ useTopic: () => ({}) }));

const installs = () =>
  vi.mocked(invoke).mock.calls.filter(([name]) => name === "agent_install");
let now = Date.now();

beforeEach(() => {
  // Past the availability cache of the test before.
  now += 60_000;
  vi.useFakeTimers({ toFake: ["Date"], now });
  Object.assign(host, {
    npm: true,
    found: false,
    running: false,
    refuse: null,
  });
  saveAgentSettings({ ...DEFAULT_AGENT_SETTINGS, builtins: hostBuiltins });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
});

function show(id: string, command: string) {
  const checked = vi.fn();
  const ui = render(() => (
    <InstallAgent
      agent={{ id, label: "Agent" }}
      command={command}
      onChecked={checked}
    />
  ));
  flush();
  return { ui, checked };
}

it("shows the fixed command, sends only the agent, and checks again at the end", async () => {
  const { ui, checked } = show("kilo", "kilo --auto");
  const button = await ui.findByRole("button", { name: "Install Agent" });
  expect(button.title).toContain("npm install -g @kilocode/cli");
  for (const found of [false, true]) {
    host.found = found;
    fireEvent.click(button);
    await waitFor(() => expect(button.textContent).toBe("Installing…"));
    expect(checked).not.toHaveBeenCalledWith(found);
    host.running = false;
    await waitFor(() => expect(checked).toHaveBeenLastCalledWith(found), {
      timeout: 3000,
    });
    await waitFor(() => expect(button.textContent).toBe("Install"));
  }
  expect(installs()).toEqual(
    Array(2).fill(["agent_install", { agent: "kilo" }]),
  );
});

it("follows an install that was already running when it is shown", async () => {
  host.running = true;
  const { ui, checked } = show("pi", "pi");
  const button = await ui.findByRole("button", { name: "Install Agent" });
  await waitFor(() => expect(button).toHaveProperty("disabled", true));
  host.found = true;
  host.running = false;
  await waitFor(() => expect(checked).toHaveBeenCalledWith(true), {
    timeout: 3000,
  });
  expect(installs()).toEqual([]);
});

it("says that Node.js is needed instead of offering a button", async () => {
  host.npm = false;
  const { ui } = show("codex", "codex");
  await ui.findByText("Node.js is needed");
  expect(ui.queryByRole("button")).toBeNull();
});

it("shows why the host refused, and can be pressed again", async () => {
  host.refuse = {
    code: "x",
    message: "Open a workspace on this computer first.",
  };
  const { ui, checked } = show("claude", "claude");
  const button = await ui.findByRole("button", { name: "Install Agent" });
  fireEvent.click(button);
  expect((await ui.findByRole("alert")).textContent).toBe(host.refuse.message);
  expect(button).toHaveProperty("disabled", false);
  expect(checked).not.toHaveBeenCalled();
});

it.each([
  ["grok", "grok"],
  ["antigravity", "agy"],
  ["custom-1", "aider"],
  ["claude", "/opt/my-claude"],
])("offers nothing for %s started as %s", async (id, command) => {
  const { ui } = show(id, command);
  await Promise.resolve();
  flush();
  expect(ui.container.textContent).toBe("");
});
