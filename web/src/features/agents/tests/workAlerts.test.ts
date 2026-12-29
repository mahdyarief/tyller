import type { WorkNotice } from "@/core/commands";
import { createWorkAlerts } from "@/features/agents/workAlerts";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  acknowledge: vi.fn().mockResolvedValue(null),
  notify: vi.fn().mockResolvedValue("requested"),
  toast: vi.fn(),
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
    task: 1,
    title: "Fix it",
    label: "Done",
    kind: "finished",
    group: "new",
    read: false,
    ...over,
  }) as WorkNotice;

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
  const asks = row("new", 2, { kind: "attention", group: "needs", label: "Needs your answer" });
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
  const view = { spaceId: "a", chat: false, tasks: true };
  tell([], view);
  tell([row("t", 2), row("q", 2, { kind: "attention", group: "needs" })], view);
  expect(mocks.toast).not.toHaveBeenCalled();
  expect(mocks.acknowledge.mock.calls).toEqual([[{ kind: "dismiss", id: "t" }]]);
});

it("notifies through the browser when the page is hidden and may do so", () => {
  focused = false;
  const tell = createWorkAlerts(vi.fn(), () => false);
  tell([], undefined);
  tell([row("a", 2), row("b", 2, { group: "needs", label: "Failed" })], undefined);
  expect(mocks.notify).toHaveBeenCalledWith(
    "Failed · Alpha",
    "Fix it",
  );
  vi.stubGlobal("Notification", { permission: "default" });
  tell([row("c", 3, { group: "needs" })], undefined);
  expect(mocks.notify).toHaveBeenCalledTimes(1);
  expect(mocks.toast).not.toHaveBeenCalled();
});
