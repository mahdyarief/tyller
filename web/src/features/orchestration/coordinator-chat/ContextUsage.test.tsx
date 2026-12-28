import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { ChatChanged, ChatRecord_Serialize } from "@/core/bindings";
import { CoordinatorChat } from "../CoordinatorChat";
import { contextLabel, measuredWindow } from "./ContextUsage";
import { record, reply } from "./fixtures";

const request = vi.hoisted(() => vi.fn());
const [hint, update] = createSignal<ChatChanged>();
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({ get value() { return hint(); } }),
  useStateStreamToken: () => () => "connected",
}));

const context = {
  window: { used: 104900, size: 400000 },
  compactions: [{ before: 367800, after: 24400 }],
};
const end: ChatRecord_Serialize = {
  ...record(2, ""),
  item: { kind: "turn", state: "completed", reason: null, context },
};
const page = { nextBefore: null, records: [record(1, "Answer"), end] };
const label = "Context 104.9K / 400K · Last measured request";
const line = "Context compacted · 367.8K → 24.4K tokens";
const original = window.location.href;
afterEach(() => {
  cleanup();
  update(undefined);
  vi.unstubAllGlobals();
  request.mockReset();
  window.history.replaceState({}, "", original);
});

it("displays only confirmed facts, including one-sided and unsized notices", () => {
  expect(contextLabel({})).toBe("Context compacted");
  expect(contextLabel({ before: 1200 })).toBe("Context compacted · 1.2K tokens before");
  expect(contextLabel({ after: 450 })).toBe("Context compacted · 450 tokens after");
  const { snapshot, access } = reply({ page });
  expect(measuredWindow(snapshot, access)).toEqual(context.window);
  expect(measuredWindow(snapshot, { ...access, choiceRevision: 3 })).toBeUndefined();
  expect(measuredWindow(snapshot, { ...access, active: { agentId: "codex", modelId: "another" } })).toBeUndefined();
  expect(measuredWindow({ ...snapshot, engine: "claude" }, access)).toBeUndefined();
  for (const item of [{ kind: "newConversation" }, { kind: "turn", state: "completed", reason: null }] as const) {
    expect(measuredWindow({ ...snapshot, page: { ...page, records: [end, { ...record(3, ""), item }] } })).toBeUndefined();
  }
});

it("shows the saved status and tap details for a viewer in /app", async () => {
  window.history.replaceState({}, "", "/app");
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  request.mockResolvedValue(reply({ readOnly: true, page }));
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
  await screen.findByText(line);
  fireEvent.click(screen.getByLabelText(label));
  expect((await screen.findByRole("tooltip")).textContent).toBe(label);
  expect(request).toHaveBeenCalledTimes(1);
});

it("uses bound live activity without a snapshot request on each change", async () => {
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  const current = reply({ activeTurn: "t", state: "running" });
  request.mockResolvedValue(current);
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
  await screen.findByText("Hello");
  const change = { ...current.snapshot.change, activityAt: Date.now(), context };
  update({ ...change, activationEpoch: 3 });
  flush();
  expect(screen.queryByLabelText(label)).toBeNull();
  update(change);
  flush();
  await screen.findByText(line);
  expect(screen.getByLabelText(label)).toBeTruthy();
  update({ ...change, context: { compactions: [] } });
  flush();
  expect(screen.queryByLabelText(label)).toBeNull();
  expect(request).toHaveBeenCalledTimes(1);
});
