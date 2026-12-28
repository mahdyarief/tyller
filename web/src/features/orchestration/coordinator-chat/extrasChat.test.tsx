// @vitest-environment jsdom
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
import { reply } from "./fixtures";
import type { ChatRequest } from "@/core/bindings";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "connected",
}));

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.resetAllMocks();
});

async function mount(queue = false) {
  const messages: string[] = [];
  const tasks = vi.fn();
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind !== "sendMessage")
      return reply({ activeTurn: queue ? "active" : null });
    messages.push(action.text);
    return { kind: "accepted", request: action.request, turn: "next" };
  });
  render(() => (
    <CoordinatorChat spaceId="extras" activationEpoch={4} toggleTasks={tasks} />
  ));
  const input = await screen.findByLabelText<HTMLTextAreaElement>(
    "Message coordinator",
  );
  const type = (value: string) => {
    fireEvent.input(input, { target: { value } });
    flush();
  };
  const key = (key: string) => {
    fireEvent.keyDown(input, { key });
    flush();
  };
  return { input, type, key, tasks, messages };
}

it("recalls an accepted queue entry without sending and keeps unsafe edits intact", async () => {
  const { input, type, key, messages } = await mount(true);
  type("check\0it");
  key("Enter");
  expect(input.value).toBe("check\0it");
  expect(screen.getByText(/1 unsupported control character/)).toBeTruthy();
  expect(messages).toEqual([]);
  type("/unmatched");
  key("Enter");
  await waitFor(() => expect(input.value).toBe(""));
  key("ArrowUp");
  expect(input.value).toBe("/unmatched");
  key("Escape");
  expect(input.value).toBe("");
  expect(messages).toEqual(["/unmatched"]);
});

it("opens the existing search and tasks controls without posting commands", async () => {
  const { type, key, tasks, messages } = await mount();
  type("/tasks");
  key("Enter");
  expect(tasks).toHaveBeenCalledOnce();
  type("/search");
  key("Tab");
  expect(await screen.findByLabelText("Search chat history")).toBeTruthy();
  expect(messages).toEqual([]);
});

it.each([
  ["/model", "Agent Codex"],
  ["/settings", "Conversation settings"],
])("opens %s locally without sending a command", async (command, label) => {
  const { input, type, key, messages } = await mount();
  type(command);
  key("Enter");
  expect(await screen.findByLabelText(label)).toBeTruthy();
  expect(input.value).toBe("");
  expect(messages).toEqual([]);
});
