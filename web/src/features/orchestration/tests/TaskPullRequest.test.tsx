// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { pullRows, TaskPullRequest } from "../TaskPullRequest";

afterEach(cleanup);
const link = "https://github.com/o/r/pull/12";
const task = { id: 5, revision: 3, status: "waiting", links: ["https://github.com/o/r/pull/9", link, "1234567"] };

it("lists each linked pull request and only the exact open pull on a closed task", () => {
  const closed = { ...task, id: 6, status: "done" };
  const tasks = [task, closed, { ...task, id: 7, links: ["1234567"] }];
  expect(pullRows(tasks, []).map((row) => row.number)).toEqual([9, 12]);
  const seen = {
    task: 6,
    link,
    number: 12,
    state: "open",
    head: "a",
    checks: null,
    at: 1,
  } as const;
  expect(pullRows(tasks, [seen]).map((row) => row.task.id)).toEqual([5, 5, 6]);
  expect(pullRows(tasks, [{ ...seen, state: "merged" }])).toHaveLength(2);
});

it("reads GitHub only when asked, says it does not watch, and sets a reminder", async () => {
  const request = vi.fn().mockResolvedValueOnce({ kind: "changed" }).mockRejectedValueOnce("offline");
  const reload = vi.fn();
  const seen = { task: 5, link, number: 12, state: "open", head: "abcdef123", checks: "failed", at: Date.now() / 1000 } as const;
  render(() => <TaskPullRequest tasks={[task]} seen={[seen]} reminders={[]} canAct request={request} refresh={reload} />);
  fireEvent.click(screen.getByRole("button", { name: "2 pull requests" }));
  expect(await screen.findByText(/checks: failed at abcdef1/)).toBeTruthy();
  expect(screen.getByText(/does not watch GitHub/)).toBeTruthy();
  expect(request).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: /^Remind me of pull request #12/ }));
  expect(request.mock.calls[0][0]).toMatchObject({ kind: "remind", task: 5, revision: 3, reason: "Pull request #12" });
  const refresh = screen.getByRole<HTMLButtonElement>("button", { name: "Refresh pull request #12" });
  await waitFor(() => expect(reload).toHaveBeenCalled());
  await waitFor(() => expect(refresh.disabled).toBe(false));
  fireEvent.click(refresh);
  expect(request).toHaveBeenLastCalledWith({ kind: "readPull", task: 5, link });
  expect((await screen.findByRole("alert")).textContent).toContain("could not be read");
});

it("lets a viewer look but not act", async () => {
  render(() => <TaskPullRequest tasks={[task]} seen={[]} reminders={[]} canAct={false} request={vi.fn()} refresh={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: "2 pull requests" }));
  expect(await screen.findAllByText(/Not read yet/)).toHaveLength(2);
  expect(screen.queryByRole("button", { name: /Refresh/ })).toBeNull();
});
