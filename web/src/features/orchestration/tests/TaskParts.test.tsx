import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { partsMeta, TaskParts } from "../TaskParts";
import type { Run, TaskItem } from "../WorkerPanel";

afterEach(cleanup);

const task = (id: number, change: Partial<TaskItem> = {}): TaskItem => ({
  id,
  title: `Task ${id}`,
  revision: 1,
  status: "in_progress",
  ...change,
});
const parent = task(1);
const tasks = [
  parent,
  task(2, { parentTask: 1, byWorker: true, status: "done" }),
  task(3, { parentTask: 1, byWorker: true, runs: ["old", "r"] }),
  task(4, { parentTask: 1, status: "canceled" }),
  task(5, { parentTask: 3, byWorker: true }),
];
const run = { runId: "r", tabName: "rows", provider: "claude", status: "running", revision: 1 } as Run;
const session = { catalog: () => ({ tasks }), runs: () => [run] };

it("lists the parts of a task with their worker and opens one", () => {
  const open = vi.fn();
  const view = render(() => <TaskParts session={session} task={parent} open={open} />);
  expect(view.getByText("1/2 parts done")).toBeTruthy();
  const rows = within(view.getByRole("list", { name: "Parts" })).getAllByRole("button");
  expect(rows).toHaveLength(3);
  expect(rows[1].textContent).toContain("In progress");
  expect(rows[1].textContent).toMatch(/rows · claude/i);
  fireEvent.click(rows[1]);
  expect(open).toHaveBeenCalledWith(tasks[2]);
});

it("shows nothing for a task without parts", () => {
  const view = render(() => <TaskParts session={session} task={task(9)} />);
  expect(view.container.textContent).toBe("");
});

it("says on the card what a task belongs to and how far its parts are", () => {
  expect(partsMeta("lead", session, parent)).toBe("lead · 1/2 parts done");
  expect(partsMeta("rows", session, tasks[2], true)).toBe("rows · part of #1");
  expect(partsMeta("lead", session, parent, true)).toBe("lead");
});
