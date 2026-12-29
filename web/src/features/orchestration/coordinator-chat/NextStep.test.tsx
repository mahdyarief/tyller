// @vitest-environment jsdom

import type { ChatRecord_Serialize, ChatRequest } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import type { WorkerSession } from "../WorkerPanel";
import { record, reply } from "./fixtures";
import { rows } from "./history";
import { newestReply, nextStep } from "./NextStep";

const api = vi.hoisted(() => ({ request: vi.fn(), topic: vi.fn() }));
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: api.request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({ get value() { return api.topic(); } }),
  useStateStreamToken: () => () => "open",
}));
afterEach(() => {
  cleanup();
  api.request.mockReset();
  api.topic.mockReset();
  localStorage.clear();
});

const ask = "Run <img src=x onerror=alert(1)> **all** tests";
let turns = 0;
const event = (seq: number, turn: string | null, item: ChatRecord_Serialize["item"], source = "bot") =>
  ({ ...record(seq, ""), turn, item, source });
/** A finished turn. Each has its own ID because a sent or dismissed offer stays closed. */
function finished(change: object = {}, source = "bot", state: "completed" | "failed" = "completed") {
  const turn = `next-${++turns}`;
  const next = { space: "s", activation: 4, generation: 2, turn, task: 7, revision: 3, request: ask, ...change };
  return {
    turn,
    records: [
      event(1, turn, { kind: "user", text: "Fix it", fingerprint: "" }),
      event(2, turn, { kind: "assistant", batch: null, text: "Fixed.", partial: false, truncated: false }),
      event(3, turn, { kind: "effectEnded", operation: "codex_turn", success: true, receipt: JSON.stringify({ next }) }, source),
      event(4, turn, { kind: "turn", state, reason: null }),
    ],
  };
}

function mount(records: ChatRecord_Serialize[], send = vi.fn(), options: Parameters<typeof reply>[0] = {}, revision?: number) {
  api.request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "sendMessage") return send(action);
    if (action.kind === "listModels") return { kind: "models", engine: "codex", models: [] };
    const data = reply({ page: { records, nextBefore: null }, state: "completed", ...options });
    return { ...data, access: { ...data.access, choiceRevision: 17 } };
  });
  const session = revision === undefined ? undefined : {
    catalog: () => ({ tasks: [{ id: 7, title: "Fix", status: "done", revision }] }), props: { name: "Atlas" },
  } as unknown as WorkerSession;
  render(() => <CoordinatorChat spaceId="s" activationEpoch={4} session={session} />);
  return send;
}
const accepted = () => vi.fn(async (action: { request: string }) => ({ kind: "accepted", request: action.request, turn: "new" }));
const box = async () => (await screen.findByRole("textbox")) as HTMLTextAreaElement;

it("shows the whole request as text and sends it once, keeping the draft", async () => {
  const { turn, records } = finished();
  const send = mount(records, accepted());
  const input = await box();
  fireEvent.input(input, { target: { value: "My own draft" } });
  flush();
  expect(screen.getByText(ask)).toBeTruthy();
  expect(document.querySelector("img")).toBeNull();
  const button = screen.getByText("Do it");
  fireEvent.click(button);
  fireEvent.click(button);
  await waitFor(() => expect(screen.queryByText("Do it")).toBeNull());
  expect(send).toHaveBeenCalledOnce();
  expect(send).toHaveBeenCalledWith({
    kind: "sendMessage", request: `next/${turn}`, text: ask, generation: 2, choiceRevision: 17,
  });
  expect(input.value).toBe("My own draft");
  expect(document.activeElement).toBe(input);
});

it("reuses the key after an unconfirmed send", async () => {
  const { records } = finished();
  const send = accepted();
  send.mockRejectedValueOnce(Error("network"));
  mount(records, send);
  fireEvent.click(await screen.findByText("Do it"));
  expect((await screen.findByRole("alert")).textContent).toContain("Not confirmed");
  fireEvent.click(screen.getByText("Do it"));
  await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
  expect(send.mock.calls[0]).toEqual(send.mock.calls[1]);
});

it("explains a refusal and still allows editing", async () => {
  const { records } = finished();
  mount(records, vi.fn(async () => { throw "stale_context"; }));
  fireEvent.click(await screen.findByText("Do it"));
  expect((await screen.findByRole("alert")).textContent).toContain("out of date");
  fireEvent.click(screen.getByText("Edit first"));
  await waitFor(async () => expect((await box()).value).toBe(ask));
});

it("adds the request below an existing draft without sending", async () => {
  const send = mount(finished().records);
  const input = await box();
  fireEvent.input(input, { target: { value: "My own draft" } });
  flush();
  fireEvent.click(screen.getByText("Edit first"));
  await waitFor(() => expect(input.value).toBe(`My own draft\n\n${ask}`));
  expect(document.activeElement).toBe(input);
  expect(screen.queryByText("Do it")).toBeNull();
  expect(send).not.toHaveBeenCalled();
});

it("dismisses without sending and stays dismissed after a remount", async () => {
  const { records } = finished();
  const send = mount(records);
  fireEvent.click(await screen.findByText("Dismiss"));
  await waitFor(() => expect(screen.queryByLabelText("Suggested next step")).toBeNull());
  cleanup();
  mount(records, send);
  await screen.findByText("Fixed.");
  expect(screen.queryByText("Do it")).toBeNull();
  expect(send).not.toHaveBeenCalled();
});

it("offers native buttons in reading order", async () => {
  mount(finished().records);
  const group = await screen.findByLabelText("Suggested next step");
  const buttons = [...group.querySelectorAll("button")];
  expect(buttons.map((b) => b.textContent)).toEqual(["Do it", "Edit first", "Dismiss"]);
  expect(buttons.every((b) => b.tabIndex === 0 && !b.disabled)).toBe(true);
});

it.each([
  ["another generation", {}, { change: { activationEpoch: 4, revision: 1, generation: 3 } }, undefined],
  ["a running turn", {}, { activeTurn: "other", state: "running" as const }, undefined],
  ["a device that may not send", {}, { canAssign: false }, undefined],
  ["a task that changed", {}, {}, 4],
])("hides the offer for %s", async (_name, change, options, revision) => {
  mount(finished(change).records, vi.fn(), options, revision);
  await screen.findByText("Fixed.");
  expect(screen.queryByLabelText("Suggested next step")).toBeNull();
});

it("shows it while the task is unchanged", async () => {
  mount(finished().records, vi.fn(), {}, 3);
  expect(await screen.findByText("Do it")).toBeTruthy();
});

it("reads only a complete receipt of the host for that turn", () => {
  const read = (...args: Parameters<typeof finished>) => nextStep(rows(finished(...args).records)[0]);
  expect(read()?.request).toBe(ask);
  expect(read({}, "tool")).toBeUndefined();
  expect(read({}, "bot", "failed")).toBeUndefined();
  expect(read({ turn: "other" })).toBeUndefined();
  expect(read({ revision: "3" })).toBeUndefined();
  expect(read({ request: "" })).toBeUndefined();
  const { records } = finished();
  expect(nextStep(rows(records.slice(0, 3))[0])).toBeUndefined();
});

it("belongs to the newest reply only", async () => {
  const [old, newer] = [finished(), finished()];
  const later = newer.records.map((r) => ({ ...r, seq: r.seq + 4 }));
  expect(newestReply(rows([...old.records, ...later]))?.record.turn).toBe(newer.turn);
  mount([...old.records, event(5, null, { kind: "newConversation" })]);
  await screen.findByText("Fixed.");
  expect(screen.queryByText("Do it")).toBeNull();
});

it("disappears when a newer message arrives", async () => {
  const first = finished();
  const [revision, setRevision] = createSignal(1);
  api.topic.mockImplementation(() => ({ activationEpoch: 4, revision: revision(), generation: 2 }));
  const page = { records: first.records, nextBefore: null as number | null };
  mount(first.records);
  await screen.findByText("Do it");
  page.records = [...first.records, event(5, "later", { kind: "user", text: "Something else", fingerprint: "" })];
  api.request.mockImplementation(async () => reply({
    page, state: "completed", change: { activationEpoch: 4, revision: 2, generation: 2 },
  }));
  setRevision(2);
  await screen.findByText("Something else");
  expect(screen.queryByText("Do it")).toBeNull();
});
