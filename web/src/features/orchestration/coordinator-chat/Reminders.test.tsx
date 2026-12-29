// @vitest-environment jsdom
import type { ReminderStatus } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import type { WorkerSession } from "../WorkerPanel";
import { FollowUps } from "./FollowUps";
import { Reminders } from "./Reminders";

afterEach(cleanup);
const item = (over: Partial<ReminderStatus> = {}): ReminderStatus => ({
  task: 5, revision: 3, reason: "Check CI", due: Date.now() / 1000 + 60, told: null, byOwner: false, checkBack: false, byCoordinator: false, ...over,
});

it("names the task, the reason and the time, and cancels one", async () => {
  const request = vi.fn().mockResolvedValue({ kind: "changed" });
  const refresh = vi.fn();
  render(() => <Reminders items={[item(), item({ task: 6, told: 9 })]} canCancel request={request} refresh={refresh} />);
  expect(screen.getByText(/Task #5 · Check CI/).textContent).toContain("Reminds you");
  expect(screen.getByText(/Task #6/).textContent).toContain("Due now");
  fireEvent.click(screen.getByRole("button", { name: "Cancel reminder for task #5" }));
  expect(request).toHaveBeenCalledWith({ kind: "remind", task: 5, revision: 3, due: 0, reason: "" });
  await waitFor(() => expect(refresh).toHaveBeenCalled());
});

it("keeps a reminder that could not be cancelled, and a viewer cannot try", async () => {
  const view = render(() => <Reminders items={[item()]} canCancel request={vi.fn().mockRejectedValue("stale")} refresh={vi.fn()} />);
  fireEvent.click(screen.getByRole("button"));
  expect((await screen.findByRole("alert")).textContent).toContain("Try again");
  view.unmount();
  render(() => <Reminders items={[item()]} canCancel={false} request={vi.fn()} refresh={vi.fn()} />);
  expect(screen.queryByRole("button")).toBeNull();
});

it("leaves out the reminder of a canceled task", () => {
  const tasks = [{ id: 5, revision: 3, status: "canceled" }, { id: 6, revision: 1, status: "waiting" }];
  const session = { catalog: () => ({ tasks }), runs: () => [] } as unknown as WorkerSession;
  const wake = { reminders: [item(), item({ task: 6 })] } as unknown as Parameters<typeof FollowUps>[0]["wake"];
  render(() => <FollowUps session={session} wake={wake} canAct request={vi.fn()} refresh={vi.fn()} />);
  expect(screen.queryByText(/Task #5/)).toBeNull();
  expect(screen.getByText(/Task #6/)).toBeTruthy();
});

it("keeps the day-three hint out of the way until it is told", () => {
  const session = { catalog: () => ({ tasks: [] }), runs: () => [] } as unknown as WorkerSession;
  const wake = { reminders: [item({ checkBack: true }), item({ task: 6, checkBack: true, told: 9 }), item({ task: 7, checkBack: true, told: 9, reason: "", byCoordinator: true })] } as unknown as Parameters<typeof FollowUps>[0]["wake"];
  render(() => <FollowUps session={session} wake={wake} canAct request={vi.fn()} refresh={vi.fn()} />);
  expect(screen.queryByText(/Task #5/)).toBeNull();
  expect(screen.getByRole("button", { name: "Dismiss reminder for task #6" })).toBeTruthy();
  expect(screen.queryByText(/Task #7/)).toBeNull();
});
