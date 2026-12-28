import { cleanup, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it } from "vitest";
import { createTaskListState } from "../taskListState";
import { maintainTaskOrder } from "../taskOrder";
import type { TaskItem, WorkerSession } from "../WorkerPanel";

afterEach(cleanup);

it("inserts a new owner question above the running task without moving a focused row", () => {
  const task = (id: number, status: TaskItem["status"]): TaskItem => ({
    id,
    status,
    title: "Report",
    revision: 1,
    runs: [],
  });
  const [tasks, update] = createSignal([
    task(1, "in_progress"),
    task(2, "in_progress"),
  ]);
  const session = {
    props: {},
    runs: () => [],
    catalog: () => ({ tasks: tasks() }),
    continuing: () => undefined,
    confirmStop: () => undefined,
  } as unknown as WorkerSession;
  let state!: ReturnType<typeof createTaskListState>;
  render(() => {
    state = createTaskListState({ session });
    maintainTaskOrder(state);
    return null;
  });
  flush();
  state.holdFocus();
  flush();
  update([task(1, "planned"), task(2, "in_progress"), task(3, "needs_you")]);
  flush();
  expect(state.order()).toEqual([
    "h:needs_you",
    "t:3",
    "h:in_progress",
    "t:1",
    "t:2",
    "h:planned",
  ]);
  state.releaseFocus();
  flush();
  expect(state.order()).toEqual([
    "h:needs_you",
    "t:3",
    "h:in_progress",
    "t:2",
    "h:planned",
    "t:1",
  ]);
});
