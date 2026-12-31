// @vitest-environment jsdom
import type { WakeStatus_Serialize } from "@/core/bindings";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { WorkerSession } from "../WorkerPanel";
import { sessionKey } from "../workerSessionModel";
import { FollowUps } from "./FollowUps";

afterEach(cleanup);

function mount() {
  const scope = { bootId: "b", spaceId: "s", activationEpoch: 1 };
  const [epoch, change] = createSignal(1);
  const [answered, answer] = createSignal(false);
  const [waiting, wait] = createSignal(true);
  const [done, close] = createSignal(false);
  const request = vi.fn();
  const openChatTask = vi.fn();
  const session = {
    key: sessionKey(scope),
    get props() {
      return { ...scope, activationEpoch: epoch(), openChatTask };
    },
    catalog: () => ({
      tasks: [
        { id: 1, title: "Invoices", status: done() ? "done" : "waiting" },
        {
          id: 2,
          title: "Invoices",
          status: done() ? "done" : "needs_you",
          decision: {
            questions: [{ answer: {} }, { answer: answered() ? {} : null }, {}],
          },
        },
        { id: 3, title: "Closed", status: "done" },
        { id: 4, title: "Old", status: "canceled" },
        {
          id: 5,
          title: "Older question",
          status: done() ? "done" : "needs_you",
          decision: { question: "Approve?" },
        },
      ],
    }),
  } as unknown as WorkerSession;
  const wake = () =>
    ({
      waits: waiting()
        ? [
            { task: 1, state: "waiting" },
            { task: 2, state: "retrying" },
            { task: 1, state: "checked" },
            { task: 4, state: "waiting" },
          ]
        : [],
    }) as unknown as WakeStatus_Serialize;
  render(() => (
    <div style={{ width: "320px" }}>
      <FollowUps
        session={session}
        wake={wake()}
        canAct={false}
        request={request}
        refresh={vi.fn()}
      />
    </div>
  ));
  return { answer, wait, change, close, request, openChatTask };
}
it("keeps one compact summary with no reminders, updates pending counts and targets task IDs", () => {
  const { answer, wait, close, request, openChatTask } = mount();
  const work = screen.getByRole("region", { name: "Space work" });
  const summary = work.querySelector("summary")!;
  expect(summary.textContent).toBe("Open work 3 · 2 waits 3 decisions");
  const details = summary.closest("details");
  expect(details?.open).toBe(false);
  fireEvent.click(summary);
  flush();
  expect(details?.open).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "#2 Invoices Review decision" }));
  expect(openChatTask).toHaveBeenCalledWith(2);
  expect(screen.queryByText(/#3 Closed/)).toBeNull();
  // Decisions come first, and an action never promises a decision that is not there.
  expect([...work.querySelectorAll("li")].map((row) => row.textContent)).toEqual([
    "#2 Invoices Review decision",
    "#5 Older question Review decision",
    "#1 Invoices 1 wait · Open task",
  ]);
  answer(true);
  wait(false);
  flush();
  expect(work.querySelector("summary")).toBe(summary);
  expect(summary.textContent).toBe("Open work 3 2 decisions");
  expect(details?.open).toBe(true);
  fireEvent.click(summary);
  flush();
  expect(details?.open).toBe(false);
  close(true);
  flush();
  expect(screen.queryByLabelText(/Space work/)).toBeNull();
  expect(request).not.toHaveBeenCalled();
});
it("hides an old Space catalog when the activation changes", () => {
  const { change } = mount();
  expect(screen.getByLabelText(/Space work/)).toBeTruthy();
  change(2);
  flush();
  expect(screen.queryByLabelText(/Space work/)).toBeNull();
});

const coordinatorChat = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "connected",
}));

it("keeps one task summary after /clear and an engine change without a reminder", async () => {
  const scope = { bootId: "boot", spaceId: "summary", activationEpoch: 4 };
  const openChatTask = vi.fn();
  const session = {
    scope,
    key: sessionKey(scope),
    props: { ...scope, openChatTask },
    catalog: () => ({
      tasks: [{ id: 7, title: "Audit", revision: 1, status: "in_progress" }],
    }),
  } as unknown as WorkerSession;
  const { reply, record } = await import("./fixtures");
  const { CoordinatorChat } = await import("../CoordinatorChat");
  let cleared = false;
  coordinatorChat.mockImplementation(async ({ action }) => {
    if (action.kind === "sendMessage") {
      expect(action.text.trim()).toBe("/clear");
      cleared = true;
      return { kind: "changed", change: reply().snapshot.change };
    }
    if (!cleared) return reply();
    return reply({
      engine: "claude",
      page: {
        records: [
          { ...record(2, ""), turn: null, item: { kind: "newConversation" } },
        ],
        nextBefore: null,
      },
    });
  });
  render(() => (
    <CoordinatorChat
      spaceId={scope.spaceId}
      activationEpoch={4}
      session={session}
    />
  ));
  const input = await screen.findByLabelText("Message coordinator");
  expect(screen.getAllByLabelText(/Space work/)).toHaveLength(1);
  fireEvent.input(input, { target: { value: "/clear " } });
  flush();
  fireEvent.click(screen.getByText("Send"));
  await screen.findByText("New conversation");
  const work = screen.getByRole("region", { name: "Space work" });
  expect(work.querySelector("details")).toBeNull();
  expect(work.textContent).toBe("#7 Audit Open task");
  const open = screen.getByRole("button", { name: "#7 Audit Open task" });
  expect(open.title).toBe("#7 Audit");
  fireEvent.click(open);
  expect(openChatTask).toHaveBeenCalledWith(7);
  expect(
    coordinatorChat.mock.calls.filter(
      ([{ action }]) => action.kind === "sendMessage",
    ),
  ).toHaveLength(1);
});
