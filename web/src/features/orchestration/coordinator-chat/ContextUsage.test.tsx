import type { ChatChanged, ChatRecord_Serialize } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { ContextRing, contextLabel, measuredWindow } from "./ContextUsage";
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
const label = "Context 104.9k/400k";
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
  await screen.findByText("From the last request.");
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("104900");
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

it("opens by keyboard, orders shares and separates deferred tokens at 90%", async () => {
  const categories = [
    { name: "Skills", tokens: 4000 },
    { name: "Messages", tokens: 356000 },
    { name: "Tools (deferred)", tokens: 20000, isDeferred: true },
  ];
  render(() => <ContextRing value={{ used: 360000, size: 400000, categories }} />);
  const ring = screen.getByRole("button", { name: "Context 360k/400k" });
  expect(ring.querySelector(".text-destructive")).toBeTruthy();
  ring.focus();
  const panel = await screen.findByRole("dialog");
  expect(panel.textContent).toContain("Messages89%Skills1%Loaded on demand. Not counted in the used total.Tools20k");
  expect(screen.queryByText("From the last request.")).toBeNull();
  fireEvent.keyDown(ring, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(document.activeElement).toBe(ring);
});

it("preserves composer focus on hover and tap below the warning threshold", async () => {
  render(() => <><textarea aria-label="Message" /><ContextRing value={{ used: 899, size: 1000 }} /></>);
  const field = screen.getByRole("textbox");
  field.focus();
  const ring = screen.getByRole("button");
  expect(ring.querySelector(".text-destructive")).toBeNull();
  fireEvent.pointerEnter(ring, { pointerType: "mouse" });
  await screen.findByRole("dialog");
  expect(document.activeElement).toBe(field);
  fireEvent.pointerLeave(ring);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  fireEvent.pointerDown(ring, { pointerType: "touch" });
  fireEvent.click(ring);
  await screen.findByRole("dialog");
  expect(document.activeElement).toBe(field);
});
