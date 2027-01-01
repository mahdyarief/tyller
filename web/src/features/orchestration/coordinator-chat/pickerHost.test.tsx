// @vitest-environment jsdom

import type { ChatRequest } from "@/core/bindings";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { coordinatorReply, pendingReply } from "../tests/fixtures/coordinator";
import type { WorkerSession } from "../WorkerPanel";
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
  await screen.findByText("Fixture", { selector: 'span:not([aria-hidden="true"])' });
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

it("recovers a missed terminal update without polling after completion", async () => {
  const active = coordinatorReply();
  request.mockResolvedValueOnce({
    ...active, snapshot: { ...active.snapshot, activeTurn: "one", state: "running" },
  }).mockResolvedValue({
    ...active, snapshot: { ...active.snapshot, page: { records: [record(2, "Finished")], nextBefore: null } },
  });
  vi.useFakeTimers();
  try {
    render(() => <CoordinatorChat spaceId="a" activationEpoch={0} />);
    await vi.advanceTimersByTimeAsync(1);
    expect(screen.getByText("Stop reply")).toBeTruthy();
    await vi.advanceTimersByTimeAsync(5100);
    expect(screen.getByText("Finished")).toBeTruthy();
    await vi.advanceTimersByTimeAsync(15000);
    expect(request).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});

it("refreshes command permission after settings change without a chat event", async () => {
  const [mcp, enable] = createSignal(false);
  const session = { props: { name: "Space" }, catalog: () => ({ mcp: mcp() }) } as WorkerSession;
  request.mockImplementation(async () => {
    const data = coordinatorReply({ delegation: mcp() ? "available" : "allowCommands" });
    return { ...data, snapshot: { ...data.snapshot,
      page: { records: [record(1, "Hi")], nextBefore: null } } };
  });
  render(() => <CoordinatorChat spaceId="a" activationEpoch={0} session={session} />);
  await screen.findByText("Hi");
  expect(screen.queryByLabelText("Worker permission")).toBeNull();
  fireEvent.click(screen.getByLabelText("Chat settings"));
  fireEvent.click(await screen.findByRole("button", { name: "Set up worker approval" }));
  await screen.findByText("Allow workers");
  enable(true);
  flush();
  await vi.waitFor(() => expect(screen.queryByLabelText("Worker permission")).toBeNull());
  expect(request).toHaveBeenCalledTimes(2);
});
