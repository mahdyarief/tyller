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
import { record, reply } from "./fixtures";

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

it("keeps owner answers separate from composer shortcuts, paste and drops", async () => {
  const actions: ChatRequest["action"][] = [];
  const session = {
    props: { name: "Coordinator" },
    catalog: () => ({
      tasks: [
        {
          id: 2,
          title: "Export",
          revision: 3,
          status: "needs_you",
          decision: {
            revision: 3,
            question: "Which format?",
            choices: [],
            confirm: false,
          },
        },
      ],
    }),
  } as unknown as import("../WorkerPanel").WorkerSession;
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "snapshot" || action.kind === "updates") return reply();
    actions.push(action);
    return { kind: "accepted", request: "request", turn: "next" };
  });
  render(() => (
    <CoordinatorChat spaceId="answers" activationEpoch={4} session={session} />
  ));
  const composer = await screen.findByLabelText<HTMLTextAreaElement>(
    "Message coordinator",
  );
  const answer =
    await screen.findByLabelText<HTMLTextAreaElement>("Your answer");
  fireEvent.input(composer, { target: { value: "Keep draft" } });
  answer.focus();
  fireEvent.input(answer, { target: { value: "/search" } });
  flush();
  for (const key of ["ArrowUp", "Escape", "Tab", "Enter"]) {
    expect(fireEvent.keyDown(answer, { key })).toBe(true);
  }
  const data = {
    types: ["Files", "text/plain"],
    files: [new File(["image"], "image.png", { type: "image/png" })],
    getData: () => "pasted",
  };
  expect(fireEvent.paste(answer, { clipboardData: data })).toBe(true);
  expect(fireEvent.drop(answer, { dataTransfer: data })).toBe(false);
  flush();
  expect(screen.queryByLabelText("Search chat history")).toBeNull();
  expect(composer.value).toBe("Keep draft");
  expect(answer.value).toBe("/search");
  expect(actions).toEqual([]);
  fireEvent.click(
    screen
      .getByLabelText("Needs you")
      .querySelector("button") as HTMLButtonElement,
  );
  await waitFor(() =>
    expect(actions).toEqual([
      {
        kind: "answerTask",
        task: 2,
        revision: 3,
        text: "/search",
        close: false,
      },
    ]),
  );
  expect(composer.value).toBe("Keep draft");
});

it("starts a new conversation from the list or send button and retains Up recall", async () => {
  const { input, type, key } = await mount();
  type("check the queue");
  key("Enter");
  await waitFor(() => expect(input.value).toBe(""));
  const page = reply().snapshot.page;
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind !== "sendMessage") return reply({ page });
    expect(action.text.trim()).toBe("/clear");
    if (page.records.length === 1)
      page.records.push(
        { ...page.records[0], seq: 2, turn: null, item: { kind: "newConversation" } },
        { ...record(3, "Fresh reply"), turn: "after" },
      );
    return { kind: "changed", change: reply().snapshot.change };
  });
  type("/cl");
  expect(await screen.findByText("Start a new conversation")).toBeTruthy();
  key("Enter");
  const divider = await screen.findByText("New conversation");
  expect(divider.querySelector("time")?.textContent).toMatch(/\d/);
  expect(screen.getByText("Hello")).toBeTruthy();
  expect(screen.getByText("Fresh reply")).toBeTruthy();
  type("/clear ");
  fireEvent.click(screen.getByText("Send"));
  await waitFor(() => expect(input.value).toBe(""));
  expect(screen.getAllByText("New conversation")).toHaveLength(1);
  key("ArrowUp");
  expect(input.value).toBe("check the queue");
});

it("explains the busy refusal without offering delivery retry", async () => {
  const { type, key } = await mount(true);
  request.mockRejectedValueOnce("turn_busy");
  type("/clear");
  key("Enter");
  expect(await screen.findByText("Wait for the reply or stop it first.")).toBeTruthy();
  expect(screen.queryByText("Retry message")).toBeNull();
});
