import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import AgentSelect from "../AgentSelect";
import StopRequests, { type StopRequest } from "../StopRequests";

vi.mock("@/features/agents", async () => {
  const { DEFAULT_AGENT_SETTINGS, enabledAgentProfiles } = await import(
    "@/features/agents/lib/profiles"
  );
  const custom = {
    id: "custom-5a3i2f3v2v0p",
    label: "Command Code",
    command: "cmd",
    enabled: false,
    integration: null,
    icon: "agent",
    brief: { kind: "manual" },
    modelFlag: null,
  };
  return {
    enabledAgentProfiles,
    agentSettings: () => ({ ...DEFAULT_AGENT_SETTINGS, custom: [custom] }),
  };
});

afterEach(cleanup);

const request = (patch: Partial<StopRequest> = {}): StopRequest => ({
  id: "req-1",
  runId: "run-1",
  tabName: "implement",
  provider: "claude",
  ...patch,
});

function setup(requests: StopRequest[], disabled = false) {
  const decide = vi.fn<(id: string, allow: boolean) => void>();
  const view = render(() => (
    <StopRequests requests={requests} disabled={disabled} decide={decide} />
  ));
  flush();
  return { view, decide };
}

it("lists pending stop requests with name and provider", () => {
  const { view } = setup([
    request(),
    request({
      id: "req-2",
      runId: "run-2",
      tabName: "review",
      provider: "codex",
    }),
  ]);
  expect(view.getByText("implement (claude) · stop requested")).toBeTruthy();
  expect(view.getByText("review (codex) · stop requested")).toBeTruthy();
});

it("shows a custom agent's label, also when it is off, and never its id", () => {
  const { view } = setup([
    request({ provider: "custom-5a3i2f3v2v0p" }),
    request({ id: "req-2", tabName: "old", provider: "custom-removed" }),
  ]);
  expect(view.getByText("implement (Command Code) · stop requested")).toBeTruthy();
  expect(view.getByText("old (Agent) · stop requested")).toBeTruthy();
  const select = render(() => (
    <AgentSelect
      label="Agent"
      value="custom-5a3i2f3v2v0p"
      disabled={false}
      onChange={vi.fn()}
    />
  ));
  expect(select.getByRole("button", { name: /^Agent/ }).textContent).toBe(
    "Command Code",
  );
});

it("decides confirm and deny per request", () => {
  const { view, decide } = setup([request(), request({ id: "req-2" })]);
  const confirms = view.getAllByRole("button", { name: "Confirm stop" });
  const denies = view.getAllByRole("button", { name: "Deny" });
  fireEvent.click(confirms[0]);
  fireEvent.click(denies[1]);
  expect(decide).toHaveBeenNthCalledWith(1, "req-1", true);
  expect(decide).toHaveBeenNthCalledWith(2, "req-2", false);
});

it("disables buttons while disabled", () => {
  const { view } = setup([request()], true);
  expect(
    (view.getByRole("button", { name: "Confirm stop" }) as HTMLButtonElement)
      .disabled,
  ).toBe(true);
  expect(
    (view.getByRole("button", { name: "Deny" }) as HTMLButtonElement).disabled,
  ).toBe(true);
});

it("renders nothing without requests", () => {
  const { view } = setup([]);
  expect(view.queryByRole("button", { name: "Confirm stop" })).toBeNull();
});
