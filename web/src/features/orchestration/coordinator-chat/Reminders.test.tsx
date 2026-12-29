// @vitest-environment jsdom
import type { ReminderStatus } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { Reminders } from "./Reminders";

afterEach(cleanup);
const item = (over: Partial<ReminderStatus> = {}): ReminderStatus => ({
  task: 5, revision: 3, reason: "Check CI", due: Date.now() / 1000 + 60, told: null, byOwner: false, ...over,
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
