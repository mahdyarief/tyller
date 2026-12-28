import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { TaskItemRow } from "../TaskItemRow";
import type {
  Run,
  TaskItem,
  WorkerResult,
  WorkerSession,
} from "../WorkerPanel";

afterEach(cleanup);

const run: Run = {
  runId: "r",
  tabName: "worker",
  status: "reported",
  revision: 1,
  canTakeover: false,
  report: "Output",
};

function row(change: Partial<TaskItem>, catalog: WorkerResult = {}, chat = false) {
  const focus = vi.fn();
  const [opened, setOpened] = createSignal(false);
  const onOpen = vi.fn(() => {
    setOpened(true);
  });
  const session = {
    props: { focus, chat },
    catalog: () => catalog,
    runs: () => catalog.runs ?? [],
    focus,
    busy: () => false,
    continuing: () => undefined,
    confirmStop: () => undefined,
  } as unknown as WorkerSession;
  const task: TaskItem = {
    id: 1,
    title: "Export",
    revision: 1,
    runs: ["r"],
    status: "waiting",
    ...change,
  };
  const view = render(() => (
    <TaskItemRow
      task={task}
      session={session}
      now={100}
      opened={opened()}
      onOpen={onOpen}
      proposals={catalog.proposals}
    />
  ));
  flush();
  return { ...within(view.getByRole("article")), focus, onOpen };
}

it("offers the reported result with details folded and ignores an ended legacy terminal", () => {
  const view = row(
    { setBy: "tyller", note: "Reported, coordinator checks it" },
    { runs: [run], coordinatorState: { state: "ended" } },
  );
  expect(view.queryByText("Coordinator ended")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Review result" }));
  expect(view.onOpen).toHaveBeenCalledOnce();
});

it("does not promote progress or a past attempt to a result", () => {
  const view = row(
    { runs: ["old", "r"] },
    {
      runs: [run],
      finished: [{ taskId: "old", state: "done" }],
      coordinator: 3,
    },
  );
  expect(view.getByText("Review task")).toBeTruthy();
  expect(view.queryByText("Review result")).toBeNull();
});

it("uses the latest finished result even with an older tab open", () => {
  const view = row(
    { runs: ["r", "new"] },
    {
      runs: [run],
      finished: [{ taskId: "new", state: "done", report: "New" }],
    },
  );
  fireEvent.click(view.getByRole("button", { name: "Review result" }));
  flush();
  expect(view.getByText("New")).toBeTruthy();
  expect(view.queryByText("Output")).toBeNull();
});

it("prioritizes the host approval over a question and stored waiting without granting rights", () => {
  const view = row(
    { status: "needs_you", reason: "approval", stored: "waiting" },
    { runs: [{ ...run, status: "question", tabId: 3 }], canStart: false },
  );
  expect(view.getByText("Awaiting approval")).toBeTruthy();
  expect(
    view.queryByText(/Approve the worker|Open tab|Review result/),
  ).toBeNull();
});

it("links to a visible question tab without offering a send action", () => {
  const view = row(
    { status: "needs_you", reason: "question" },
    { runs: [{ ...run, status: "question", tabId: 3, canSend: false }] },
  );
  expect(view.queryByRole("form")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Open tab" }));
  expect(view.focus).toHaveBeenCalledWith(3);
});

it.each(["done", "canceled"] as const)(
  "suppresses stale decisions on %s",
  (stored) => {
    const view = row(
      { stored, status: stored, reason: "question", setBy: "tyller" },
      { runs: [{ ...run, status: "question", tabId: 3 }] },
    );
    expect(view.queryByText(/Review result|Open tab/)).toBeNull();
    expect(!!view.queryByText("Worker reported done")).toBe(stored === "done");
  },
);

it.each([[true, "Start worker"], [false, "Approve 1"]] as const)("names the approval control when chat is %s", (chat, label) => {
  const view = row(
    { status: "needs_you", reason: "approval" },
    {
      proposals: [
        {
          id: "p",
          member: {
            task: 1,
            tabName: "tests",
            provider: "codex",
            brief: "Run",
          },
        },
      ],
    },
    chat,
  );
  expect(
    view.getByText(`To approve tests, choose “${label}”.`),
  ).toBeTruthy();
});

it("keeps the stop decision in the existing approval bar", () => {
  const view = row(
    { status: "needs_you", reason: "stop" },
    { stops: [{ id: "s", runId: "r", tabName: "tests", provider: "codex" }] },
  );
  expect(
    view.getByText("Review the stop request for tests in the approval bar."),
  ).toBeTruthy();
});

it("keeps a manual brief reachable after collapsing details", () => {
  const view = row(
    { status: "needs_you", reason: "brief" },
    { runs: [{ ...run, status: "waiting_paste", byHand: true, tabId: 7 }] },
  );
  fireEvent.click(view.getByRole("button", { name: "Open tab" }));
  expect(view.focus).toHaveBeenCalledWith(7);
  expect(view.queryByRole("form")).toBeNull();
});

it("does not infer a worker outcome from a person closing the task", () => {
  const view = row({ status: "done", setBy: "person" }, { runs: [run] });
  expect(view.queryByText("Worker reported done")).toBeNull();
});

it("distinguishes progress from the system review note and ignores lookalike human text", () => {
  const view = row(
    {
      status: "in_progress",
      setBy: "person",
      note: "Reported, coordinator checks it",
    },
    { runs: [run] },
  );
  expect(view.queryByText("Waiting for worker")).toBeNull();
  expect(view.queryByText("Review result")).toBeNull();
});

it("does not send a reviewer to a previous result after history expires", () => {
  const view = row(
    {
      runs: ["old", "r"],
      setBy: "tyller",
      note: "Reported, coordinator checks it",
    },
    { finished: [{ taskId: "old", state: "done", report: "Old result" }] },
  );
  expect(view.getByText("Review result")).toBeTruthy();
  expect(view.queryByRole("button", { name: "Review result" })).toBeNull();
});

it("shows running without a review prompt while the Coordinator works alone", () => {
  const view = row({ status: "in_progress", runs: [] });
  expect(view.getByText("Running")).toBeTruthy();
  expect(view.queryByText("Review task")).toBeNull();
});
