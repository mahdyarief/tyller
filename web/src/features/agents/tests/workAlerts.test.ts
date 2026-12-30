import type { WorkNotice } from "@/core/commands";
import { createWorkAlerts } from "@/features/agents/workAlerts";
import fixture from "@/features/orchestration/tests/fixtures/work.json";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  acknowledge: vi.fn().mockResolvedValue(null),
  notify: vi.fn().mockResolvedValue("requested"),
  toast: Object.assign(vi.fn(), { dismiss: vi.fn() }),
  sound: vi.fn(),
}));
vi.mock("@/core/commands", () => ({
  commands: { agentAcknowledge: mocks.acknowledge },
}));
vi.mock("@/features/agents/lib/notify", () => ({ osNotify: mocks.notify }));
vi.mock("@/features/agents/lib/sound", () => ({
  playAgentNotificationSound: mocks.sound,
}));
vi.mock("@/ui/toast", () => ({ toast: mocks.toast }));

const row = (id: string, at: number, over: Partial<WorkNotice> = {}) =>
  ({
    id,
    at,
    spaceId: "a",
    spaceName: "Alpha",
    activationEpoch: 1,
    revision: 2,
    task: 1,
    title: "Fix it",
    label: "Done",
    kind: "finished",
    group: "new",
    read: false,
    ...over,
  }) as WorkNotice;

const visible = {
  spaceId: "a",
  chat: false,
  tasks: true,
  decisions: [{ spaceId: "a", activationEpoch: 1, task: 1, revision: 2 }],
};

let focused = true;
beforeEach(() => {
  focused = true;
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  vi.stubGlobal("Notification", { permission: "granted" });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

it("tells only what is new since the page opened, once", async () => {
  const tell = createWorkAlerts(vi.fn(), () => true);
  tell([row("old", 1)], undefined);
  expect(mocks.toast).not.toHaveBeenCalled();
  const asks = row("new", 2, {
    kind: "attention",
    group: "needs",
    label: "Needs your answer",
  });
  tell([row("old", 1), asks], undefined);
  tell([row("old", 1), asks], undefined);
  expect(mocks.toast).toHaveBeenCalledTimes(1);
  expect(mocks.toast.mock.calls[0][0]).toBe("Needs your answer · Alpha");
  await vi.waitFor(() => expect(mocks.sound).toHaveBeenCalledTimes(1));
});

it("never interrupts for a result, on screen or away", () => {
  const tell = createWorkAlerts(vi.fn(), () => true);
  tell([], undefined);
  tell([row("a", 2)], undefined);
  focused = false;
  tell([row("a", 2), row("b", 3)], undefined);
  expect(mocks.toast).not.toHaveBeenCalled();
  expect(mocks.notify).not.toHaveBeenCalled();
  expect(mocks.sound).not.toHaveBeenCalled();
});

it("leaves out the view on screen and settles what finished there", () => {
  const tell = createWorkAlerts(vi.fn(), () => true);
  const view = visible;
  tell([], view);
  tell([row("t", 2), row("q", 2, { kind: "attention", group: "needs" })], view);
  expect(mocks.toast).not.toHaveBeenCalled();
  expect(mocks.acknowledge.mock.calls).toEqual([
    [
      {
        kind: "seen-work",
        id: "t",
        spaceId: "a",
        activationEpoch: 1,
        revision: 2,
        task: 1,
        chatId: null,
      },
    ],
  ]);
});

it("notifies through the browser when the page is hidden and may do so", () => {
  focused = false;
  const tell = createWorkAlerts(vi.fn(), () => false);
  tell([], undefined);
  tell(
    [row("a", 2), row("b", 2, { group: "needs", label: "Failed" })],
    undefined,
  );
  expect(mocks.notify).toHaveBeenCalledWith("Failed · Alpha", "Fix it");
  vi.stubGlobal("Notification", { permission: "default" });
  tell([row("c", 3, { group: "needs" })], undefined);
  expect(mocks.notify).toHaveBeenCalledTimes(1);
  expect(mocks.toast).not.toHaveBeenCalled();
});

it("retires a peer's answered question and alerts once for a replacement revision", () => {
  const tell = createWorkAlerts(vi.fn(), () => false);
  const ask = (revision: number) =>
    row("a", 10, {
      kind: "attention",
      group: "needs",
      activationEpoch: 1,
      question: {
        revision,
        question: "Continue?",
        choices: [],
        confirm: false,
      },
    });
  tell([], undefined);
  tell([ask(1)], undefined);
  tell([ask(2)], undefined);
  tell([ask(2)], undefined);
  expect(mocks.toast).toHaveBeenCalledTimes(2);
  tell([], undefined);
  expect(mocks.toast.dismiss).toHaveBeenCalledWith("a");
  expect(mocks.acknowledge).not.toHaveBeenCalled();
  expect(mocks.sound).not.toHaveBeenCalled();
});

it("respects mute and focus without replaying an old decision", () => {
  const tell = createWorkAlerts(vi.fn(), () => false);
  const ask = (at: number) =>
    row("a", at, { kind: "attention", group: "needs" });
  tell([], undefined);
  tell([ask(1)], undefined, false);
  tell([ask(1)], undefined);
  tell([ask(2)], visible);
  focused = false;
  tell([ask(3)], visible);
  focused = true;
  tell([ask(3)], undefined);
  expect(mocks.notify).toHaveBeenCalledTimes(1);
  expect(mocks.toast).not.toHaveBeenCalled();
  expect(mocks.acknowledge).not.toHaveBeenCalled();
});

it("does not use list focus as proof for other decisions or a worker terminal", () => {
  const tell = createWorkAlerts(vi.fn(), () => false);
  const ask = (id: string, more: Partial<WorkNotice>) =>
    row(id, 1, { group: "needs", kind: "attention", ...more });
  tell([], visible);
  tell(
    [
      ask("shown", {}),
      ask("other", { task: 2 }),
      ask("terminal", { leafId: 7 }),
      ask("activated", { activationEpoch: 2 }),
      ask("changed", { revision: 3 }),
    ],
    visible,
  );
  expect(mocks.toast.mock.calls[0][1].description).toBe("Fix it · and 3 more");
  expect(mocks.acknowledge).not.toHaveBeenCalled();
});

it("uses the desktop focus contract on the web and announces a revised blocker", () => {
  const tell = createWorkAlerts(vi.fn(), () => true);
  const requests = fixture.focus.decisions.map(
    ({ task, questionRevision, ...identity }) =>
      row(identity.spaceId, 10, {
        ...identity,
        task,
        group: "needs",
        kind: "attention",
        question: {
          revision: questionRevision,
          question: "Which?",
          choices: [],
          confirm: false,
        },
      }),
  );
  tell([], fixture.focus);
  tell(requests, fixture.focus);
  expect(mocks.toast).not.toHaveBeenCalled();
  tell([{ ...requests[0], revision: 6 }, requests[1]], fixture.focus);
  expect(mocks.toast).toHaveBeenCalledOnce();
});

it("does not replay a restored question on reconnect or refresh, but tells its replacement", () => {
  const tell = createWorkAlerts(vi.fn(), () => false);
  const pending = row("a", 10, { kind: "attention", group: "needs" });
  const saved = { ...pending, restoredQuestionRevision: 2 };
  const live = (revision: number) => ({
    ...pending,
    question: { revision, question: "Which?", choices: [], confirm: false },
  });
  tell([], undefined);
  tell([saved], undefined);
  tell([live(2)], undefined);
  tell([saved], undefined);
  tell([live(2)], undefined);
  expect(mocks.toast).not.toHaveBeenCalled();
  expect(mocks.notify).not.toHaveBeenCalled();
  tell([live(3)], undefined);
  tell([live(3)], undefined);
  expect(mocks.toast).toHaveBeenCalledOnce();
});

it("acknowledges only a result delivered to the visible chat", () => {
  const tell = createWorkAlerts(vi.fn(), () => false);
  const result = (id: string) => row(id, 10, { task: null, chatId: id });
  const current = {
    spaceId: "a",
    tasks: false,
    chat: true,
    visibleChat: { id: "left", activationEpoch: 1, revision: 2 },
  };
  tell([result("left"), result("right")], current);
  expect(mocks.acknowledge).toHaveBeenCalledExactlyOnceWith({
    kind: "seen-work",
    id: "left",
    spaceId: "a",
    activationEpoch: 1,
    revision: 2,
    task: null,
    chatId: "left",
  });
  tell([result("right"), { ...result("left"), revision: 3 }], current);
  expect(mocks.acknowledge).toHaveBeenCalledTimes(1);
});

it("acknowledges each delivered revision once, including a change of destination", () => {
  const tell = createWorkAlerts(vi.fn(), () => false);
  const show = (id: string, revision: number) => {
    const view = {
      spaceId: "a",
      chat: true,
      tasks: false,
      visibleChat: { id, activationEpoch: 1, revision },
    };
    const work = [row("chat:a", 10, { task: null, chatId: id, revision })];
    tell(work, view);
    tell(work, view);
  };
  show("base", 17);
  show("side", 17);
  show("side", 26);
  expect(
    mocks.acknowledge.mock.calls.map(([r]) => [r.id, r.chatId, r.revision]),
  ).toEqual([
    ["chat:a", "base", 17],
    ["chat:a", "side", 17],
    ["chat:a", "side", 26],
  ]);
});
