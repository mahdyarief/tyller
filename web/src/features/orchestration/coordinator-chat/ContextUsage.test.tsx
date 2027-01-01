import type { ChatChanged, ChatRecord_Serialize } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { ContextRing, contextLabel, contextReading, measuredWindow } from "./ContextUsage";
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
  const read = (over: object, who: Parameters<typeof measuredWindow>[1] = access) => measuredWindow({ ...snapshot, ...over }, who);
  const after = (item: ChatRecord_Serialize["item"]) => read({ page: { ...page, records: [end, { ...record(3, ""), item }] } });
  expect(read({})).toEqual({ seq: 2, window: context.window, lastKnown: false });
  expect(read({}, { ...access, choiceRevision: 3 })?.window).toBeUndefined();
  expect(read({}, { ...access, active: { agentId: "codex", modelId: "another" } })?.window).toBeUndefined();
  expect(read({ engine: "claude" })?.window).toBeUndefined();
  expect(after({ kind: "newConversation" })?.window).toBeUndefined();
  // A turn without a reading keeps the older one, unless it compacted the context.
  const turn = { kind: "turn", state: "completed", reason: null } as const;
  expect(after(turn)).toEqual({ seq: 2, window: context.window, lastKnown: true });
  expect(after({ ...turn, context: { compactions: [{ after: 24400 }] } })?.window).toBeUndefined();
  for (const window of [{ used: 0, size: 400000 }, { used: 5, size: 0 }])
    expect(after({ ...turn, context: { window, compactions: [] } })?.lastKnown).toBe(true);
});

it("keeps a live reading only for the same chat, session and model", () => {
  const live = { window: { used: 200000, size: 400000 }, compactions: [] };
  const { snapshot, access } = reply({ page, activeTurn: "t" });
  const [view, set] = createSignal<{ snapshot?: typeof snapshot; access: typeof access; context?: typeof context | typeof live }>({ snapshot, access, context: live });
  let reading!: ReturnType<typeof contextReading>;
  render(() => {
    reading = contextReading({ snapshot: () => view().snapshot, access: () => view().access, progress: () => ({ context: view().context }) });
    return null;
  });
  const now = (next: Partial<ReturnType<typeof view>>) => {
    set({ snapshot, access, ...next });
    flush();
    const r = reading();
    return r?.window && [r.window.used, !!r.lastKnown];
  };
  expect(now({ context: live })).toEqual([200000, false]);
  expect(now({})).toEqual([200000, true]);
  expect(now({ context: { compactions: [{ after: 24400 }] } as never })).toBeUndefined();
  now({ context: live });
  // A paired page drops its snapshot while it is offline.
  expect(now({ snapshot: undefined })).toBeUndefined();
  expect(now({})).toEqual([200000, true]);
  const pending = { agentId: "claude", modelId: null } as const;
  expect(now({ access: { ...access, pending }, context: live })).toBeUndefined();
  expect(now({})).toEqual([200000, true]);
  const cleared = { ...record(3, ""), item: { kind: "newConversation" } } as const;
  expect(now({ snapshot: { ...snapshot, page: { ...page, records: [...page.records, cleared] } } })).toBeUndefined();
  now({ context: live });
  expect(now({ access: { ...access, active: { agentId: "codex", modelId: "another" } } })).toBeUndefined();
  // Back on the first model only its own record counts.
  expect(now({})).toEqual([104900, true]);
  now({ context: live });
  expect(now({ snapshot: { ...snapshot, change: { ...snapshot.change, generation: 3 } } })).toEqual([104900, true]);
});

it("explains a missing and an old reading by keyboard", async () => {
  const [reading, set] = createSignal<Parameters<typeof ContextRing>[0]["reading"]>();
  render(() => <ContextRing reading={reading()} />);
  const ring = screen.getByRole("button", { name: "Context unknown" });
  expect(ring.textContent).toBe("—");
  ring.focus();
  expect((await screen.findByRole("dialog")).textContent).toContain("No context reading for this model");
  set({ seq: 1, window: context.window, lastKnown: true });
  flush();
  expect(ring.getAttribute("aria-label")).toBe(`${label}, last known`);
  expect(screen.getByRole("dialog").textContent).toContain("Last known");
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
  expect(screen.getByLabelText("Context unknown")).toBeTruthy();
  update(change);
  flush();
  await screen.findByText(line);
  expect(screen.getByLabelText(label)).toBeTruthy();
  update({ ...change, context: { compactions: [] } });
  flush();
  expect(screen.getByLabelText(`${label}, last known`)).toBeTruthy();
  expect(request).toHaveBeenCalledTimes(1);
});

it("opens by keyboard, orders shares and separates deferred tokens at 90%", async () => {
  const categories = [
    { name: "Skills", tokens: 4000 },
    { name: "Messages", tokens: 356000 },
    { name: "Tools (deferred)", tokens: 20000, isDeferred: true },
  ];
  render(() => <ContextRing reading={{ seq: 1, window: { used: 360000, size: 400000, categories } }} />);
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
  render(() => <><textarea aria-label="Message" /><ContextRing reading={{ seq: 1, window: { used: 899, size: 1000 } }} /></>);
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
