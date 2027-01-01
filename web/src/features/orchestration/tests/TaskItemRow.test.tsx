import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { TaskItemRow } from "../TaskItemRow";
import {
  currentRunId,
  isNeverStartedRun,
  taskAttempts,
} from "../TaskRowModel";
import type {
  FinishedTask,
  Run,
  TaskItem,
  WorkerResult,
  WorkerSession,
} from "../WorkerPanel";
import { noteOf, waitingLabel } from "../waitingLabel";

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
  const setTaskStatus = vi.fn();
  const [opened, setOpened] = createSignal(false);
  const onOpen = vi.fn(() => {
    setOpened(true);
  });
  const session = {
    worktreeRoot: () => undefined,
    props: { focus },
    scope: { spaceId: "s", activationEpoch: 1 },
    act,
    setTaskStatus,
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
      onToggleOpened={() => setOpened((value) => !value)}
      proposals={catalog.proposals}
    />
  ));
  flush();
  return { ...within(view.getByRole("article")), focus, onOpen, setTaskStatus };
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
  expect(view.queryByRole("button", { name: "View result" })).toBeNull();
  fireEvent.click(view.getByText("Export"));
  flush();
  expect(view.getByText(/Review result$/)).toBeTruthy();
});

it("keeps the task open without claiming a run for coordinator-only work", () => {
  const view = row({ status: "in_progress", runs: [] });
  expect(view.getByText("In progress")).toBeTruthy();
  expect(view.queryByText("Review task")).toBeNull();
});

it("keeps a finished worker distinct from an open task and its checks", () => {
  const view = row(
    {
      status: "in_progress",
      phases: [{ name: "test", done: false, now: true }],
      reviewResult: "passed",
    },
    { finished: [{ taskId: "r", state: "done", tabName: "oak" }] },
  );
  expect(view.getByText("In progress")).toBeTruthy();
  expect(view.getByText(/oak · finished/)).toBeTruthy();
  expect(view.getByText("Test")).toBeTruthy();
  expect(view.getByText("Review passed").parentElement?.textContent).toBe(
    "Review passed · Tests not checked",
  );
  expect(view.queryByText("Running")).toBeNull();
});

it.each([
  [{ status: "running" }, "Running"],
  [{ status: "running", complete: true }, "In progress"],
  [{ status: "complete", free: true }, "In progress"],
  [{ status: "stopped" }, "In progress"],
  [{ status: "failed" }, "Failed"],
] as const)(
  "describes the current run %j without changing task status",
  (state, label) => {
    const view = row(
      { status: "in_progress" },
      { runs: [{ ...run, ...state }], canSetStatus: true },
    );
    expect(
      view.getByRole("button", { name: /Status: In progress/ }).textContent,
    ).toBe(label);
  },
);

it.each([
  ["needs_you", { status: "needs_you", reason: "question" }, {}],
  [null, { setBy: "tyller", note: "Reported, coordinator checks it" }, {}],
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

it("keeps a long note to one line and shows all of it in the open card", () => {
  const height = vi
    .spyOn(Element.prototype, "scrollHeight", "get")
    .mockReturnValue(200);
  try {
    const view = row({ note: "First line\n\nLast line" });
    expect(view.getByText(/First line/).className).toBe("truncate");
    expect(view.queryByRole("button", { name: "Show more" })).toBeNull();
    fireEvent.click(view.getByText("Export"));
    flush();
    const note = view.getByText(/First line/);
    expect(note.classList.contains("line-clamp-3")).toBe(true);
    const more = view.getByRole("button", { name: "Show more" });
    expect(more.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(more);
    flush();
    expect(note.classList.contains("line-clamp-3")).toBe(false);
    expect(note.textContent).toContain("First line\n\nLast line");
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
  expect(view.queryByText("Check the page")).toBeNull();
  expect(view.getByRole("button", { name: "Copy prompt and open tab" }).textContent).toBe("Copy prompt");
  fireEvent.click(view.getByText("Export"));
  flush();
  expect(view.getByText("Check the page")).toBeTruthy();
  expect(view.getByRole("button", { name: "Copy & open tab" })).toBeTruthy();
  expect(view.queryByRole("button", { name: "Copy prompt and open tab" })).toBeNull();
  expect(view.queryByText("Failed")).toBeNull();
  expect(view.queryByRole("button", { name: "Mark as reported" })).toBeNull();
});

it("lets the owner report for a manual agent that runs", async () => {
  const manual: Run = {
    ...run, report: undefined, status: "running", provider: "freebuff",
    byHand: true, canReport: true, tabId: 7, revision: 3,
  };
  const act = vi.fn();
  const view = row({ status: "in_progress" }, { runs: [manual] }, act);
  expect(view.getByText(/^Freebuff may not report by itself\./)).toBeTruthy();
  expect(view.getByRole("button", { name: "Open tab" })).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: /^More:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Mark as reported" }));
  expect(act).toHaveBeenCalledWith({ kind: "markReported", runId: "r", revision: 3 });
  cleanup();
  const automatic = row({ status: "in_progress" }, { runs: [{ ...manual, canReport: undefined }] });
  expect(automatic.queryByText(/may not report by itself/)).toBeNull();
  fireEvent.click(automatic.getByRole("button", { name: /^More:/ }));
  await screen.findByRole("menuitem", { name: "Open tab" });
  expect(screen.queryByRole("menuitem", { name: "Mark as reported" })).toBeNull();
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

it("shows the prompt to copy by hand when the browser refuses the copy", async () => {
  vi.stubGlobal("navigator", { clipboard: { writeText: vi.fn().mockRejectedValue(new Error("denied")) }, userAgent: "" });
  try {
    const view = row({ status: "needs_you", reason: "brief" }, { runs: [{
      ...run, report: undefined, status: "waiting_paste", provider: "freebuff", byHand: true, tabId: 7, brief: "Check the page",
    }] });
    fireEvent.click(view.getByRole("button", { name: "Copy prompt and open tab" }));
    expect(await view.findByText(/^Couldn't copy/)).toBeTruthy();
    expect(view.getByText("Check the page")).toBeTruthy();
    expect(view.focus).not.toHaveBeenCalled();
  } finally {
    vi.unstubAllGlobals();
  }
});

it("cancels a task from More only for a person who may set its status", async () => {
  const view = row({ note: "Stopped" }, { canSetStatus: true, runs: [{ ...run, status: "stopped", tabId: 7 }] });
  fireEvent.click(view.getByRole("button", { name: /^More:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Cancel task" }));
  expect(view.setTaskStatus).toHaveBeenCalledExactlyOnceWith(1, 1, "canceled");
  cleanup();
  const reader = row({ note: "Stopped" }, { runs: [{ ...run, status: "stopped", tabId: 7 }] });
  fireEvent.click(reader.getByRole("button", { name: /^More:/ }));
  await screen.findByRole("menuitem", { name: "Open tab" });
  expect(screen.queryByRole("menuitem", { name: "Cancel task" })).toBeNull();
});

const title = (view: ReturnType<typeof row>) => view.getByText("Export").parentElement!;

it.each<[string, Partial<TaskItem>, WorkerResult]>([
  ["nobody has it yet", { runs: [] }, {}],
  ["its one reason fits", { runs: [], note: "Stopped" }, {}],
  ["its worker left nothing", { note: "The worker could not start." }, { finished: [{ taskId: "r", state: "failed" }] }],
  ["its history only says that it was added", { runs: [], activity: 1 }, {}],
  ["all its links are on the closed card", { runs: [], links: ["https://github.com/o/r/pull/5"] }, {}],
])("is no control when %s", (_, change, catalog) => {
  const view = row(change, catalog);
  expect(title(view).tagName).toBe("DIV");
  expect(title(view).hasAttribute("aria-expanded")).toBe(false);
  expect(view.queryByRole("button", { name: "Export" })).toBeNull();
});

it.each<[string, Partial<TaskItem>, WorkerResult, RegExp]>([
  ["done means", { runs: [], doneMeans: "All rows" }, {}, /All rows/],
  ["a report", { note: "Follow up" }, { finished: [{ taskId: "r", state: "stopped", report: "Half done" }] }, /Half done/],
  ["a file", {}, { finished: [{ taskId: "r", state: "done", artifact: "out.csv" }] }, /out\.csv/],
  ["an earlier attempt", { runs: ["old", "r"] }, { finished: [{ taskId: "old", state: "failed", tabName: "first" }] }, /1 failed attempt/],
  ["an answered question", { runs: [], decision: { revision: 1, question: "Which format?", choices: [], recommended: null, confirm: false, answer: "CSV" } }, {}, /Your answer: CSV/],
  ["messages", {}, { runs: [{ ...run, report: undefined, messages: [{ sender: "coordinator", text: "Look here" }] }] }, /Look here/],
  ["a prompt", { status: "needs_you", reason: "brief" }, { runs: [{ ...run, report: undefined, status: "waiting_paste", brief: "Do it", tabId: 7 }] }, /Do it/],
  ["more links than fit", { runs: [], links: [1, 2, 3, 4].map((n) => `https://github.com/o/r/pull/${n}`) }, {}, /^(?!.*Task).*#1$/],
])("opens to show %s", (_, change, catalog, text) => {
  const view = row(change, catalog);
  expect(view.queryByText(text)).toBeNull();
  expect(title(view).getAttribute("aria-expanded")).toBe("false");
  fireEvent.click(title(view));
  flush();
  expect(title(view).getAttribute("aria-expanded")).toBe("true");
  expect(view.getByText(text)).toBeTruthy();
});

it("opens a card whose reason does not fit on its line", () => {
  const wide = vi.spyOn(Element.prototype, "scrollWidth", "get").mockReturnValue(500);
  try {
    expect(title(row({ runs: [], note: "A long reason" })).tagName).toBe("BUTTON");
  } finally {
    wide.mockRestore();
  }
});

it("opens a card that has only a history, and closes one that was opened to comment", async () => {
  const past = row({ runs: [], activity: 2 });
  fireEvent.click(title(past));
  flush();
  expect(title(past).getAttribute("aria-expanded")).toBe("true");
  expect(past.queryByRole("region", { name: "Activity" })).toBeNull();
  fireEvent.click(past.getByText("2 events"));
  expect(await past.findByRole("region", { name: "Activity" })).toBeTruthy();
  expect(past.queryByRole("textbox")).toBeNull();
  cleanup();
  const bare = row({ runs: [], activity: 1 }, { canSetStatus: true });
  fireEvent.click(bare.getByRole("button", { name: /^More:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Comment" }));
  expect(await bare.findByRole("textbox", { name: "Comment on Export" })).toBeTruthy();
  fireEvent.click(title(bare));
  flush();
  expect(title(bare).tagName).toBe("DIV");
});

it("says who canceled a task instead of an old warning, and shows the result of an earlier attempt once", async () => {
  const hash = "2ed720bb4e774e03026141a33b4eae1445f410b6";
  const view = row(
    { status: "canceled", setBy: "person", updatedAt: 50, note: "Worker disconnected. Check the terminal.", runs: ["a", "b", "c", "r"] },
    { finished: [
      { taskId: "a", state: "failed", tabName: "one" },
      { taskId: "b", state: "failed", tabName: "two" },
      { taskId: "c", state: "done", tabName: "three", report: `### Ready\n\nPushed ${hash}.` },
      { taskId: "r", state: "ended", tabName: "four", tabId: 7 },
    ] },
  );
  expect(view.queryByText(/disconnected/)).toBeNull();
  expect(view.queryByText(/Canceled by you/)).toBeNull();
  fireEvent.click(title(view));
  flush();
  expect(view.getByText("Canceled by you · just now")).toBeTruthy();
  expect(view.queryByText(/disconnected/)).toBeNull();
  expect(view.queryByRole("button", { name: "Open tab" })).toBeNull();
  const result = within(view.getByRole("region", { name: "From an earlier attempt · three" }));
  expect((await result.findByRole("heading", { name: "Ready" })).textContent).toBe("Ready");
  expect(result.getByRole("button", { name: `Copy ${hash}` }).textContent).toBe("2ed720b");
  expect(view.getAllByText("Ready")).toHaveLength(1);
  expect(view.getByText("2 failed attempts").closest("details")?.open).toBe(false);
});

it("keeps the pull request on a closed card and its commits in the open one", () => {
  const view = row({ status: "done", links: ["#4", "1111111"] } as never);
  expect(view.getByText("#4")).toBeTruthy();
  expect(view.queryByText("1111111")).toBeNull();
  fireEvent.click(title(view));
  flush();
  expect(view.getByText("1111111")).toBeTruthy();
});

it("names uncommitted work on a closed card and keeps an ordinary folder for the open one", () => {
  const checkout = { root: "/p", path: "/p", task: 1, state: "retained", dirty: false };
  const plain = row({ status: "done", checkout } as never);
  expect(plain.queryByText("Shared folder")).toBeNull();
  fireEvent.click(title(plain));
  flush();
  expect(plain.getByText("Shared folder")).toBeTruthy();
  cleanup();
  const dirty = row({ status: "done", checkout: { ...checkout, dirty: true } } as never);
  const fold = dirty.getByText("Shared folder · Uncommitted changes").closest("details");
  expect(fold?.open).toBe(false);
});

it("keeps the result when only a note that is no longer shown says the same", () => {
  const view = row({ status: "canceled", setBy: "person", note: "Half done" }, { finished: [{ taskId: "r", state: "stopped", report: "Half done" }] });
  fireEvent.click(title(view));
  flush();
  expect(view.getByText("Half done").closest("section")?.getAttribute("aria-label")).toBe("Last report");
});

it("says why the worker failed once, before its report", () => {
  const view = row({ note: "Limit reached" }, { finished: [{ taskId: "r", state: "failed", report: "Limit reached" }] });
  if (title(view).tagName === "BUTTON") fireEvent.click(title(view));
  flush();
  expect(view.getAllByText(/Limit reached/)).toHaveLength(1);
});

it("leaves work that a restart stopped with the Coordinator and out of Needs you", () => {
  const task: TaskItem = {
    id: 14,
    title: "Sync",
    revision: 3,
    runs: ["gone"],
    status: "waiting",
    setBy: "tyller",
    note: "Tyller restarted and this work stopped. The Coordinator checks what is done and goes on.",
  };
  expect(waitingLabel(task)).toBeUndefined();
  expect(waitingLabel(task, undefined, "ended")).toBeUndefined();
  expect(waitingLabel({ ...task, note: "Reported, coordinator checks it" })).toBe("Ready for review");
  expect(waitingLabel({ ...task, note: "Something else" })).toBe("Needs check");
  const reported = { ...task, note: "Reported, coordinator checks it" };
  expect(noteOf(reported)).toBe(reported.note);
  expect(noteOf({ ...reported, reportsTo: "lead" })).toBe("Reported, lead checks it");
  expect(noteOf({ ...task, note: "Something else", reportsTo: "lead" })).toBe("Something else");
});

const liveRun = (runId: string, status = "running"): Run => ({
  runId,
  tabName: runId,
  status,
  revision: 1,
  canTakeover: false,
});

const refusedStart = (taskId: string, extra: Partial<FinishedTask> = {}): FinishedTask => ({
  taskId,
  state: "failed",
  startedAt: 1000,
  endedAt: 1000,
  ...extra,
});

it("currentRunId skips refused starts that follow the real worker", () => {
  const ids = ["real", "fail"];
  const runs = [liveRun("real")];
  const finished = [refusedStart("fail", { provider: "commandcode" })];
  expect(currentRunId(ids, runs, finished)).toBe("real");
  // The real worker may already have ended: its genuine finished record wins.
  const ended = [
    { taskId: "real", state: "stopped", startedAt: 1, endedAt: 50 },
    refusedStart("fail"),
  ];
  expect(currentRunId(ids, [], ended)).toBe("real");
});

it("currentRunId keeps a genuine quick failure and falls back when all were refused", () => {
  const quick = [{ taskId: "f", state: "failed", startedAt: 1, endedAt: 42 }];
  expect(currentRunId(["f"], [], quick)).toBe("f");
  const allRefused = [refusedStart("a"), refusedStart("b")];
  expect(currentRunId(["a", "b"], [], allRefused)).toBe("b");
  expect(currentRunId(undefined, [], [])).toBeUndefined();
});

it("isNeverStartedRun requires a failed, checkout-less, zero-duration record", () => {
  expect(isNeverStartedRun(refusedStart("x"))).toBe(true);
  expect(isNeverStartedRun({ state: "failed", startedAt: 1, endedAt: 2 })).toBe(false);
  expect(
    isNeverStartedRun({
      state: "failed",
      checkout: {} as unknown as FinishedTask["checkout"],
      startedAt: 1,
      endedAt: 1,
    }),
  ).toBe(false);
  expect(isNeverStartedRun(undefined)).toBe(false);
});

it("taskAttempts makes the real run current and keeps refused starts in history", () => {
  const ids = ["real", "fail"];
  const runs = [liveRun("real")];
  const finished = [refusedStart("fail")];
  const collapsed = taskAttempts(ids, runs, finished, false);
  expect(collapsed.current?.id).toBe("real");
  expect(collapsed.history).toHaveLength(0);
  const expanded = taskAttempts(ids, runs, finished, true);
  expect(expanded.current?.id).toBe("real");
  expect(expanded.history.map((item) => item.id)).toContain("fail");
});

it("does not badge a waiting live worker Failed when refused starts are the newest runs", () => {
  const real: Run = {
    ...run,
    runId: "real",
    tabName: "studio-rest",
    provider: "codex",
    status: "running",
    quietSince: undefined,
  };
  const phantom = refusedStart("phantom", {
    tabName: "rest-check-38",
    provider: "commandcode",
  });
  const view = row(
    {
      status: "waiting",
      setBy: "tyller",
      note: "Another worker of this task is still open and has not reported done.",
      runs: ["real", "phantom"],
    },
    { runs: [real], finished: [phantom] },
  );
  const article = view.getByText("Export").closest("article")!;
  expect(article.textContent).toContain("studio-rest");
  expect(article.textContent).not.toContain("rest-check-38");
  expect(article.textContent).not.toContain("Failed");
  expect(article.getAttribute("data-accent")).not.toBe("failed");
});
