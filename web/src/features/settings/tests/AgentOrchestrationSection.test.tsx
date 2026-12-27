import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { choose } from "@/ui/tests/choose";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { AgentOrchestrationSection } from "../AgentOrchestrationSection";

const bridge = vi.hoisted(() => ({
  remote: true,
  snapshot: vi.fn(),
  command: vi.fn(),
  read: (): unknown => null,
  grant: null as null | { input: boolean; tabs: boolean; app: boolean },
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: bridge.snapshot,
}));
vi.mock("../mcp/McpManager", () => ({
  default: (props: { spaceId: string }) => (
    <div data-testid="mcp-manager">{props.spaceId}</div>
  ),
}));
vi.mock("@/core/commands", () => ({
  commands: { workspaceCommand: bridge.command },
}));
vi.mock("@/core/remoteWorkspace", () => ({
  isRemoteWorkspace: () => bridge.remote,
  hasFullAccess: () =>
    bridge.grant?.input === true &&
    bridge.grant?.tabs === true &&
    bridge.grant?.app === true,
  getRemoteContext: () =>
    bridge.grant
      ? {
          session: { id: "browser", label: "remote" },
          grant: bridge.grant,
          documentNonce: "a".repeat(32),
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

const stamp = { bootId: "test", rev: "4" };
const alpha = {
  id: "a",
  name: "Alpha",
  orchestrationManage: true,
  orchestration: { enabled: false, revision: 2, activationEpoch: 2 },
};
const beta = { ...alpha, id: "b", name: "Beta", orchestrationManage: false };
const initial = { stamp, spaces: [alpha, beta], activeId: "a" };

afterEach(() => {
  cleanup();
  bridge.remote = true;
  bridge.grant = null;
  vi.resetAllMocks();
});

it("pins the selected Space across remote focus changes and fails closed on revocation", async () => {
  const [state, update] = createSignal(initial);
  bridge.read = state;
  const view = render(() => <AgentOrchestrationSection />);
  const control = await view.findByRole("switch", {
    name: "Agent Orchestration for Alpha",
  });
  update({ ...initial, activeId: "b" });
  flush();
  fireEvent.change(control, { target: { checked: true } });
  await vi.waitFor(() =>
    expect(bridge.command).toHaveBeenCalledWith(
      {
        kind: "setOrchestration",
        spaceId: "a",
        enabled: true,
        expectedRevision: 2,
        activationEpoch: 2,
      },
      stamp,
    ),
  );
  update({ ...initial, activeId: "b", spaces: [beta] });
  flush();
  expect(view.queryByRole("switch")).toBeNull();
  expect(
    view.getByRole("button", { name: "Space Select a Space" }),
  ).toBeTruthy();
  await choose(view.getByRole("button", { name: /^Space/ }), "Beta");
  expect(await view.findByText(/needs permission to manage/)).toBeTruthy();
  expect(view.getByText("Off")).toBeTruthy();
  expect(view.queryByRole("switch")).toBeNull();
  expect(bridge.snapshot).not.toHaveBeenCalled();
});

it("loads a restricted desktop snapshot and surfaces conflicts without retrying", async () => {
  bridge.remote = false;
  bridge.snapshot.mockResolvedValue(initial);
  bridge.command.mockRejectedValueOnce(new Error("stale_context"));
  const view = render(() => <AgentOrchestrationSection />);
  const control = await view.findByRole("switch", {
    name: "Agent Orchestration for Alpha",
  });
  expect(bridge.snapshot).toHaveBeenCalledWith(
    "orchestration_settings_snapshot",
  );
  fireEvent.change(control, { target: { checked: true } });
  expect(await view.findByText(/stale_context/)).toBeTruthy();
  expect(bridge.command).toHaveBeenCalledTimes(1);
});

it("distinguishes chat from running terminal workers", async () => {
  bridge.remote = true;
  bridge.grant = null;
  bridge.read = () => initial;
  const view = render(() => <AgentOrchestrationSection />);
  await view.findByRole("switch", {
    name: "Agent Orchestration for Alpha",
  });
  expect(view.getByText(/Coordinator chat works with this switch off/)).toBeTruthy();
  expect(
    view.getByText(
      "Let agents start workers and run a terminal coordinator.",
    ),
  ).toBeDefined();
});

it("shows the MCP manager for a local Space with full access and not for SSH", async () => {
  bridge.remote = true;
  bridge.grant = { input: true, tabs: true, app: true };
  const local = {
    ...alpha,
    root: "/work/local",
    env: { kind: "local" },
  };
  const ssh = {
    ...alpha,
    id: "s",
    name: "Server",
    root: "/srv",
    env: { kind: "ssh", host: "example" },
  };
  bridge.read = () => ({ ...initial, spaces: [local, ssh], activeId: "a" });
  const view = render(() => <AgentOrchestrationSection />);
  expect((await view.findByTestId("mcp-manager")).textContent).toBe("a");
  await choose(view.getByRole("button", { name: /^Space/ }), "Server");
  flush();
  await vi.waitFor(() => expect(view.queryByTestId("mcp-manager")).toBeNull());
});

it("does not show the MCP manager to a limited browser", async () => {
  bridge.remote = true;
  bridge.grant = { input: true, tabs: true, app: false };
  const local = {
    ...alpha,
    root: "/work/local",
    env: { kind: "local" },
  };
  bridge.read = () => ({ ...initial, spaces: [local], activeId: "a" });
  const view = render(() => <AgentOrchestrationSection />);
  await view.findByRole("switch", {
    name: "Agent Orchestration for Alpha",
  });
  expect(view.queryByTestId("mcp-manager")).toBeNull();
});
