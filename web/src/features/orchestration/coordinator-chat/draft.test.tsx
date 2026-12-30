// @vitest-environment jsdom

import type { ChatRequest } from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { composerDraft } from "./draft";
import { reply } from "./fixtures";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "open",
}));
afterEach(() => {
  cleanup();
  request.mockReset();
  localStorage.clear();
});

const mount = () =>
  render(() => <CoordinatorChat spaceId="recover" activationEpoch={4} />);
it.each([
  ["stale_context", /agent and model/],
  ["model_unavailable", /Choose another model/],
  ["memory_secret", /Remove the secret/],
  ["memory_invalid", /control characters/],
])("keeps %s editable and private", async (error, reason) => {
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "sendMessage") throw error;
    const data = reply();
    return { ...data, access: { ...data.access, choiceRevision: 17 } };
  });
  mount();
  const input = (await screen.findByRole("textbox")) as HTMLTextAreaElement;
  fireEvent.input(input, { target: { value: "example" } });
  flush();
  fireEvent.click(screen.getByText("Send"));
  await screen.findByText(reason);
  expect(request.mock.calls[1][0].action).toMatchObject({
    kind: "sendMessage",
    choiceRevision: 17,
  });
  expect(input.readOnly).toBe(false);
  expect(input.value).toBe("example");
  expect(screen.queryByText(/Delivery uncertain/)).toBeNull();
  fireEvent.input(input, { target: { value: "example edited" } });
  flush();
  expect(localStorage.length).toBe(0);
});

it("reuses the request after transport failure", async () => {
  const sent: string[] = [];
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind !== "sendMessage") return reply();
    sent.push(action.request);
    if (sent.length === 1) throw Error("offline");
    return { kind: "accepted", request: action.request };
  });
  mount();
  const input = (await screen.findByRole("textbox")) as HTMLTextAreaElement;
  fireEvent.input(input, { target: { value: "once" } });
  flush();
  fireEvent.click(screen.getByText("Send"));
  await screen.findByText(/Delivery uncertain/);
  expect(input.readOnly).toBe(true);
  fireEvent.click(screen.getByText("Retry message"));
  await waitFor(() => expect(input.value).toBe(""));
  expect(sent).toEqual([sent[0], sent[0]]);
});

it("does not persist likely credentials while typing", () => {
  const composer = composerDraft("recover", 4, false);
  composer.edit("hello");
  expect(localStorage.length).toBe(1);
  composer.edit("hello sk-synthetic");
  expect(localStorage.length).toBe(0);
});

it("keeps an uncertain chat send across navigation and retries the original request once", async () => {
  const sent: ChatRequest["action"][] = [];
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind !== "sendMessage") return reply();
    sent.push(action);
    if (sent.length === 1) throw Error("offline");
    return { kind: "accepted", request: action.request, turn: "one" };
  });
  const view = mount();
  fireEvent.input(await screen.findByRole("textbox"), {
    target: { value: "once" },
  });
  flush();
  fireEvent.click(screen.getByText("Send"));
  await screen.findByText(/Delivery uncertain/);
  view.unmount();
  mount();
  const input = await screen.findByRole<HTMLTextAreaElement>("textbox");
  expect(input.value).toBe("once");
  expect(sent).toHaveLength(1);
  fireEvent.click(screen.getByText("Retry message"));
  await waitFor(() => expect(input.value).toBe(""));
  expect(sent).toEqual([sent[0], sent[0]]);
});
