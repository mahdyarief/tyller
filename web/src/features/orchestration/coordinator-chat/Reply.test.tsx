// @vitest-environment jsdom

import type { ChatRecord_Serialize, ChatRequest } from "@/core/bindings";
import { writeClipboardText } from "@/core/textClipboard";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { record, reply } from "./fixtures";
import { answerOf, excerpt, requestFor, withReply } from "./replyQuote";

const api = vi.hoisted(() => ({ request: vi.fn() }));
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: api.request } }));
vi.mock("@/core/state", () => ({ useTopic: () => ({}), useStateStreamToken: () => () => "open" }));
vi.mock("@/core/textClipboard", () => ({ writeClipboardText: vi.fn(async () => {}) }));

const answer = "## Done\n\n- all checks pass";
const user = (seq: number, text: string, turn: string, request: string | null = null): ChatRecord_Serialize => ({
  ...record(seq, ""), turn, request, item: { kind: "user", text, fingerprint: "" },
});
const said = (seq: number, text: string, turn: string, partial = false) => ({ ...record(seq, text, partial), turn });
const state = (seq: number, turn: string, state: "running" | "completed"): ChatRecord_Serialize => ({
  ...record(seq, ""), turn, item: { kind: "turn", state, reason: null },
});
const first = [user(1, "Check it", "t1"), said(2, answer, "t1"), state(3, "t1", "completed")];

let space = 0;
let outcome: () => unknown;
/** Every test has its own chat, because an unsent reply outlives the view. */
function mount(records: ChatRecord_Serialize[], more: Parameters<typeof reply>[0] = {}) {
  api.request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "sendMessage") {
      outcome();
      return { kind: "accepted", request: action.request, turn: "new" };
    }
    if (action.kind === "page") return { kind: "page", page: { records: first, nextBefore: null } };
    return reply({ page: { records, nextBefore: null }, ...more });
  });
  space++;
  return view();
}
const view = () => render(() => <CoordinatorChat spaceId={`reply${space}`} activationEpoch={4} />);
const box = () => screen.getByRole<HTMLTextAreaElement>("textbox");
const strip = () => screen.queryByRole("group", { name: "Replying to Coordinator" });
const sent = () => api.request.mock.calls.map(([r]) => r.action).filter((a) => a.kind === "sendMessage");
const type = (text: string) => fireEvent.input(box(), { target: { value: text } });
async function pick() {
  fireEvent.click(await screen.findByRole("button", { name: "Reply" }));
  await waitFor(() => expect(strip()).toBeTruthy());
}
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
  outcome = () => {};
});
outcome = () => {};

it("has one Copy and then Reply under a finished answer", async () => {
  mount(first);
  const row = await screen.findByRole("group", { name: "Answer actions" });
  const names = within(row).getAllByRole("button").map((button) => [button.getAttribute("aria-label"), button.title]);
  expect(names).toEqual([["Copy answer", "Copy answer"], ["Reply", "Reply"]]);
  expect(screen.getAllByRole("button", { name: /Copy/ })).toHaveLength(1);
  // Below the answer.
  expect(screen.getByText("all checks pass").compareDocumentPosition(row)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  fireEvent.click(within(row).getByRole("button", { name: "Copy answer" }));
  expect(writeClipboardText).toHaveBeenCalledWith(answer);
  expect(await within(row).findByRole("button", { name: "Copied answer" })).toBeTruthy();
});

it("has no actions while the answer is still written, and hides older ones only from a mouse", async () => {
  mount([...first, user(4, "More", "t2"), said(5, "Second", "t2"), state(6, "t2", "completed"),
    user(7, "And", "t3"), state(8, "t3", "running"), said(9, "Writing", "t3", true)], { state: "running", activeTurn: "t3" });
  await screen.findByText("Writing");
  const rows = screen.getAllByRole("group", { name: "Answer actions" });
  expect(rows).toHaveLength(2);
  for (const row of rows) expect(row.className).toContain("[@media(hover:hover)]:opacity-0");
  expect(screen.getByText("Writing").closest("article")?.querySelector("[aria-label='Reply']")).toBeNull();
  cleanup();
  mount(first);
  expect((await screen.findByRole("group", { name: "Answer actions" })).className).not.toContain("opacity-0");
});

it("shows the reference in the message box and drops it by button or Escape", async () => {
  mount(first);
  await pick();
  expect(strip()?.textContent).toBe("Replying to Coordinator·Done");
  expect(document.activeElement).toBe(box());
  fireEvent.click(screen.getByRole("button", { name: "Cancel reply" }));
  await waitFor(() => expect(strip()).toBeNull());
  await pick();
  fireEvent.keyDown(box(), { key: "Escape" });
  await waitFor(() => expect(strip()).toBeNull());
  type("Plain");
  fireEvent.click(await screen.findByRole("button", { name: "Send" }));
  await waitFor(() => expect(sent()).toHaveLength(1));
  expect(sent()[0].text).toBe("Plain");
  expect(answerOf(sent()[0].request)).toBeUndefined();
});

it("sends the quote with the words once, and keeps it across a remount until then", async () => {
  mount(first);
  await pick();
  // The quote alone is no message.
  expect(screen.getByRole<HTMLButtonElement>("button", { name: "Send" }).disabled).toBe(true);
  cleanup();
  view();
  await waitFor(() => expect(strip()).toBeTruthy());
  type("Fix the rest");
  fireEvent.click(await screen.findByRole("button", { name: "Send" }));
  await waitFor(() => expect(strip()).toBeNull());
  expect(sent()[0].text).toBe("> Replying to the earlier message from Coordinator:\n> Done\n>\n> all checks pass\n\nFix the rest");
  expect(answerOf(sent()[0].request)).toEqual({ turn: "t1", seq: 3 });
  expect(box().value).toBe("");
  // Arrow up brings back the words, not the quote.
  await waitFor(() => expect(box().readOnly).toBe(false));
  fireEvent.keyDown(box(), { key: "ArrowUp" });
  await waitFor(() => expect(box().value).toBe("Fix the rest"));
});

it("gives back the words and the reference when the host refuses", async () => {
  mount(first);
  outcome = () => { throw { code: "invalid_request" }; };
  await pick();
  type("Fix the rest");
  fireEvent.click(await screen.findByRole("button", { name: "Send" }));
  await screen.findByText("Message not sent. Check the message and try again.");
  expect(box().value).toBe("Fix the rest");
  expect(strip()).toBeTruthy();
});

it("repeats an unconfirmed reply unchanged", async () => {
  mount(first);
  outcome = () => { throw Error("lost"); };
  await pick();
  type("Fix the rest");
  fireEvent.click(await screen.findByRole("button", { name: "Send" }));
  await screen.findByText(/Delivery uncertain/);
  expect(screen.queryByRole("button", { name: "Reply" })).toBeNull();
  expect(screen.getByRole<HTMLButtonElement>("button", { name: "Cancel reply" }).disabled).toBe(true);
  outcome = () => {};
  fireEvent.click(screen.getByRole("button", { name: "Retry message" }));
  await waitFor(() => expect(strip()).toBeNull());
  expect(sent()[1]).toEqual(sent()[0]);
});

const replied = (request: string | null) =>
  user(4, withReply("Fix the rest", { turn: "t1", seq: 3, excerpt: excerpt(answer) }), "t2", request);

it("shows what a sent message replies to and goes there, with the focus for a key press", async () => {
  const scroll = vi.fn();
  Element.prototype.scrollIntoView = scroll;
  mount([...first, replied(requestFor({ turn: "t1", seq: 3 }, "id"))]);
  const chip = await screen.findByRole("button", { name: /Replied to Coordinator/ });
  expect(chip.parentElement?.parentElement?.textContent).toBe("Replied to Coordinator·DoneFix the rest");
  fireEvent.click(chip, { detail: 0 });
  await waitFor(() => expect(scroll).toHaveBeenCalled());
  const original = screen.getByText("all checks pass").closest("article");
  expect(scroll.mock.contexts[0]).toBe(original);
  expect(document.activeElement).toBe(original);
});

it("loads an original that is not on the page, and says so when it is gone", async () => {
  mount([replied(requestFor({ turn: "t1", seq: 3 }, "id"))]);
  fireEvent.click(await screen.findByRole("button", { name: /Replied to Coordinator/ }));
  await screen.findByText("all checks pass");
  expect(api.request).toHaveBeenCalledWith(expect.objectContaining({ action: { kind: "page", before: 4 } }));
  cleanup();
  mount([replied(requestFor({ turn: "gone", seq: 2 }, "id"))]);
  fireEvent.click(await screen.findByRole("button", { name: /Replied to Coordinator/ }));
  expect((await screen.findByRole("alert")).textContent).toBe("The original message is unavailable.");
});

it("shows a quote without a link when the message names no answer", async () => {
  mount([replied(null)]);
  expect(await screen.findByText("Replied to Coordinator")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Replied/ })).toBeNull();
  flush();
});
