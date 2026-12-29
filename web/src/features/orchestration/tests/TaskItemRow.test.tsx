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

vi.mock("@/features/agents", async (original) => ({
  ...(await original<object>()),
  enabledAgentProfiles: () => [{ id: "freebuff", label: "Freebuff" }],
}));

afterEach(cleanup);

const run: Run = {
  runId: "r",
  tabName: "worker",
  status: "reported",
  revision: 1,
  canTakeover: false,
  report: "Output",
};

function row(change: Partial<TaskItem>, catalog: WorkerResult = {}, act = vi.fn()) {
  const focus = vi.fn();
  const [opened, setOpened] = createSignal(false);
  const onOpen = vi.fn(() => {
    setOpened(true);
  });
  const session = {
    worktreeRoot: () => undefined,
    props: { focus },
    act,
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
  fireEvent.click(view.getByRole("button", { name: "View result" }));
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
  expect(view.queryByText(/(Review|View) result/)).toBeNull();
});

it("uses the latest finished result even with an older tab open", () => {
  const view = row(
    { runs: ["r", "new"] },
    {
      runs: [run],
      finished: [{ taskId: "new", state: "done", report: "New" }],
    },
  );
  fireEvent.click(view.getByRole("button", { name: "View result" }));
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
    view.queryByText(/To approve|Open tab|View result/),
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
    expect(view.queryByText(/View result|Open tab/)).toBeNull();
    expect(!!view.queryByText("Worker reported done")).toBe(stored === "done");
  },
);

it("names the matching action outside Coordinator chat", () => {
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
  );
  expect(
    view.getByText("To approve tests, choose “Approve 1”."),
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
  expect(view.queryByText(/(Review|View) result/)).toBeNull();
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
  expect(view.queryByRole("button", { name: "View result" })).toBeNull();
});

it("shows running without a review prompt while the Coordinator works alone", () => {
  const view = row({ status: "in_progress", runs: [] });
  expect(view.getByText("Running")).toBeTruthy();
  expect(view.queryByText("Review task")).toBeNull();
});

it.each([
  ["needs_you", { status: "needs_you", reason: "question" }, {}],
  ["needs_you", { setBy: "tyller", note: "Reported, coordinator checks it" }, {}],
  ["failed", {}, { runs: [{ ...run, status: "failed" }] }],
  [null, { status: "in_progress" }, { runs: [{ ...run, status: "running" }] }],
  [null, { status: "done" }, { runs: [{ ...run, status: "failed" }] }],
] as [string | null, Partial<TaskItem>, WorkerResult][])(
  "marks the card edge %s for %o",
  (accent, change, catalog) => {
    const card = row(change, catalog).getByText("Export").closest("article")!;
    expect(card.getAttribute("data-accent")).toBe(accent);
    expect(card.className.includes("border-l-2")).toBe(accent !== null);
  },
);

it("names the review state, provider and task number without opening the task", () => {
  const view = row(
    { setBy: "tyller", note: "Reported, coordinator checks it" },
    { runs: [{ ...run, provider: "claude" }] },
  );
  expect(view.getByText("Reported, coordinator checks it")).toBeTruthy();
  expect(view.getByText(/worker · claude · .*Task #1/i)).toBeTruthy();
});

it("clamps a long note and opens it in place", () => {
  const height = vi
    .spyOn(Element.prototype, "scrollHeight", "get")
    .mockReturnValue(200);
  try {
    const view = row({ note: "First line\n\nLast line" });
    const note = view.getByText(/First line/);
    expect(note.classList.contains("line-clamp-3")).toBe(true);
    const more = view.getByRole("button", { name: "Show more" });
    expect(more.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(more);
    flush();
    expect(note.classList.contains("line-clamp-3")).toBe(false);
    expect(note.textContent).toBe("First line\n\nLast line");
    fireEvent.click(view.getByRole("button", { name: "Show less" }));
    flush();
    expect(note.classList.contains("line-clamp-3")).toBe(true);
  } finally {
    height.mockRestore();
  }
});

it("offers no Show more for a note that fits", () => {
  const view = row({ note: "Short" });
  expect(view.getByText("Short")).toBeTruthy();
  expect(view.queryByRole("button", { name: "Show more" })).toBeNull();
});

it("asks to paste a manual agent's prompt with one main action, never as failed", () => {
  const manual: Run = {
    ...run, report: undefined, status: "waiting_paste", provider: "freebuff",
    byHand: true, canReport: true, tabId: 7, brief: "Check the page",
  };
  const view = row({ status: "needs_you", reason: "brief" }, { runs: [manual] });
  expect(view.getByText("Waiting for paste")).toBeTruthy();
  expect(view.getByText(/^Paste the prompt in the Freebuff tab\. Copy the prompt, then /)).toBeTruthy();
  expect(view.getByText("Check the page")).toBeTruthy();
  expect(view.getByRole("button", { name: "Copy & open tab" })).toBeTruthy();
  expect(view.queryByText("Failed")).toBeNull();
  expect(view.queryByRole("button", { name: "Mark as reported" })).toBeNull();
});

it("lets the owner report for a manual agent that runs", () => {
  const manual: Run = {
    ...run, report: undefined, status: "running", provider: "freebuff",
    byHand: true, canReport: true, tabId: 7, revision: 3,
  };
  const act = vi.fn();
  const view = row({ status: "in_progress" }, { runs: [manual] }, act);
  expect(view.getByText(/^Freebuff may not report by itself\./)).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Mark as reported" }));
  expect(act).toHaveBeenCalledWith({ kind: "markReported", runId: "r", revision: 3 });
  cleanup();
  const automatic = row({ status: "in_progress" }, { runs: [{ ...manual, canReport: undefined }] });
  expect(automatic.queryByRole("button", { name: "Mark as reported" })).toBeNull();
});

it("shows why a manual agent could not start", () => {
  const note = "This agent is not installed, or its program is not on PATH.";
  const view = row(
    { setBy: "tyller", note },
    { finished: [{ taskId: "r", state: "failed", provider: "freebuff" }] },
  );
  expect(view.getByText("Failed")).toBeTruthy();
  expect(view.getByText(note)).toBeTruthy();
});
