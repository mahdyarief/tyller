import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TaskSuggestions } from "../TaskSuggestions";
import type { Run, TaskItem, WorkerResult, WorkerSession } from "../WorkerPanel";

beforeEach(() => localStorage.clear());
afterEach(cleanup);

const asking: TaskItem = {
  id: 1, title: "Export", status: "needs_you", reason: "question", revision: 1, runs: ["r"],
};
const question = (questionRevision: number): Run => ({
  runId: "r", tabName: "w", status: "question", revision: 1, questionRevision, canTakeover: false,
});

function mount(tasks: TaskItem[], spaceId = "A") {
  const [catalog, setCatalog] = createSignal<WorkerResult | undefined>({ tasks });
  const [runs, setRuns] = createSignal([question(1)]);
  const [error, setError] = createSignal("");
  const onOpen = vi.fn();
  const session = { scope: { spaceId }, catalog, runs, error } as unknown as WorkerSession;
  render(() => <TaskSuggestions session={session} onOpen={onOpen} />);
  flush();
  return { onOpen, setCatalog, setRuns, setError };
}
const strip = () => screen.queryByRole("region", { name: "Suggestions" });

it("opens a task and does nothing else", () => {
  const { onOpen } = mount([asking]);
  expect(screen.getByText("Asks a question you have not answered")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Open #1 Export" }));
  expect(onOpen).toHaveBeenCalledWith(asking);
});

it("keeps a dismissal per Space after reopening, until the worker asks again", () => {
  mount([asking]);
  fireEvent.click(screen.getByRole("button", { name: "Dismiss #1 Export" }));
  flush();
  expect(strip()).toBeNull();
  expect(localStorage.getItem("tyller.tasks.dismissed")).not.toContain("Export");
  cleanup();
  mount([asking], "B");
  expect(strip()).toBeTruthy();
  cleanup();
  const { setRuns } = mount([asking]);
  expect(strip()).toBeNull();
  setRuns([question(2)]);
  flush();
  expect(strip()).toBeTruthy();
});

it("hides everything when access is lost or the list is gone", () => {
  const { setError, setCatalog } = mount([asking]);
  setError("permission denied");
  flush();
  expect(strip()).toBeNull();
  setError("");
  flush();
  expect(strip()).toBeTruthy();
  setCatalog({});
  flush();
  expect(strip()).toBeNull();
});

it("suggests a reported result that nobody has reviewed", () => {
  mount([{
    id: 2, title: "Report", status: "waiting", revision: 1, runs: ["done"],
    setBy: "tyller", note: "Reported, coordinator checks it",
  }]);
  expect(screen.getByText("Its result is not reviewed yet")).toBeTruthy();
});
