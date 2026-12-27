// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import type { ChatRequest } from "@/core/bindings";
import { CoordinatorChat } from "../CoordinatorChat";
import { coordinatorReply, pendingReply } from "../tests/fixtures/coordinator";
import { record } from "./fixtures";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "open",
}));
afterEach(() => {
  cleanup();
  request.mockReset();
});

it.each([true, false])("discovers the fixture adapter and saves the host choice, busy=%s", async (busy) => {
  const agent = { id: "test-agent", label: "Fixture", available: true, reason: null, models: [] };
  const choice = { agentId: agent.id, modelId: "large" };
  const models = ["small", "large"].map(id => ({ id, label: id }));
  let revision = 5;
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "listModels")
      return { kind: "models", engine: action.engine, remembered: null, models, reason: null };
    if (action.kind === "setChoice") {
      revision++;
      return { kind: "changed", change: { activationEpoch: 4, generation: 2, revision } };
    }
    const saved = revision > 5;
    const data = coordinatorReply({
      agents: [...pendingReply.access.agents, agent],
      active: saved && !busy ? choice : { agentId: agent.id, modelId: null },
      pending: saved && busy ? choice : null,
      choiceRevision: revision,
    });
    return { ...data, snapshot: {
      ...data.snapshot, activeTurn: busy ? "t" : null,
      change: { activationEpoch: 4, generation: 2, revision },
      page: { records: [{ ...record(1, "hello"), engine: agent.id }], nextBefore: null },
    } };
  });
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
  await screen.findByText("Fixture");
  expect(request.mock.calls.map(([r]) => r.action.kind)).toEqual(["snapshot"]);
  fireEvent.click(screen.getByText("Fixture · CLI default"));
  expect(request).toHaveBeenCalledWith({
    spaceId: "a", activationEpoch: 4, action: { kind: "listModels", engine: agent.id, generation: 2 },
  });
  fireEvent.click(await screen.findByLabelText("Model CLI default"));
  fireEvent.click(await screen.findByText("large"));
  fireEvent.click(await screen.findByText("Use for next message"));
  await screen.findByText(busy ? "Next message · Fixture · large" : "Fixture · large");
  expect(request).toHaveBeenCalledWith({
    spaceId: "a", activationEpoch: 4,
    action: { kind: "setChoice", engine: agent.id, model: "large", generation: 2, revision: 5 },
  });
  expect(screen.queryByRole("alert")).toBeNull();
});
