import type { ChatReply_Serialize } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { chatRequest } from "./chatRequest";
import TaskComposer from "./TaskComposer";

vi.mock("./chatRequest", () => ({ chatRequest: vi.fn() }));
const api = vi.mocked(chatRequest);
const scope = { spaceId: "work", activationEpoch: 7 };
const chat = (more = {}, change = {}) => ({
  kind: "snapshot", access: { choiceRevision: 4, ready: true, rights: {} },
  snapshot: { available: true, canAssign: true, readOnly: false, imageSupport: "supported", change: { generation: 3, ...change }, ...more },
}) as unknown as ChatReply_Serialize;

beforeEach(() => { localStorage.clear(); api.mockReset(); api.mockResolvedValue(chat()); });
afterEach(cleanup);

const field = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Comment on Ship" });
const button = () => screen.getByRole<HTMLButtonElement>("button", { name: "Send" });
function show(send: Parameters<typeof TaskComposer>[0]["send"], about = "comment/2") {
  return render(() => <TaskComposer scope={scope} about={about} label="Comment on Ship" placeholder="Comment…" limit={20} send={send}
    refused={(e) => String(e).includes("task_closed") ? "This task is closed." : undefined} />);
}
async function write(text: string) {
  fireEvent.input(field(), { target: { value: text } });
  flush();
  await waitFor(() => expect(button().disabled).toBe(false));
}

it("keeps a refused text and sends the same words as the same message", async () => {
  const send = vi.fn().mockRejectedValueOnce("task_closed").mockRejectedValueOnce("lost").mockResolvedValue(undefined);
  show(send);
  await write("Use CSV");
  fireEvent.click(button());
  expect((await screen.findByRole("alert")).textContent).toBe("This task is closed.");
  expect(field().value).toBe("Use CSV");
  await waitFor(() => expect(button().disabled).toBe(false));
  fireEvent.click(button());
  await screen.findByText("Not sent. Your text is kept. Try again.");
  await waitFor(() => expect(button().disabled).toBe(false));
  fireEvent.click(button());
  await waitFor(() => expect(field().value).toBe(""));
  const [first, second, third] = send.mock.calls.map(([message]) => message);
  expect(first).toMatchObject({ text: "Use CSV", generation: 3, choiceRevision: 4 });
  expect([second.request, third.request]).toEqual([first.request, first.request]);
});

it("restores an unsent draft for its own task only", async () => {
  const view = show(vi.fn());
  await write("Use CSV");
  view.unmount();
  const other = show(vi.fn(), "comment/3");
  expect(field().value).toBe("");
  other.unmount();
  show(vi.fn());
  expect(field().value).toBe("Use CSV");
});

it("says when the text is too long or the Coordinator cannot take it", async () => {
  api.mockResolvedValue(chat({ available: false }));
  const send = vi.fn();
  show(send);
  await screen.findByText(/cannot take a message now/);
  fireEvent.input(field(), { target: { value: "x".repeat(21) } });
  flush();
  expect(screen.getByRole("alert").textContent).toContain("1 byte over");
  expect(button().disabled).toBe(true);
  fireEvent.keyDown(field(), { key: "Enter" });
  expect(send).not.toHaveBeenCalled();
});
