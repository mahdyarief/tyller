// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import BoardColumn from "../BoardColumn";
import type { BoardTask } from "../boardRequests";
import { COLUMNS, columnOf } from "../boardState";
import { space, task } from "./fixtures";

afterEach(cleanup);

function show(row: BoardTask) {
  const open = vi.fn();
  const card = { key: `a:${row.id}`, space: space("a", "Alpha"), task: row };
  const column = COLUMNS.find(({ id }) => id === columnOf(row));
  if (!column) throw new Error("No column for task");
  render(() => (
    <BoardColumn
      column={column}
      cards={[card]}
      current
      showSpace
      now={181000}
      minute={180000}
      view={{ limit: 0, top: 0 }}
      ready
      open={open}
    />
  ));
  const title = screen.getByRole("button");
  expect(title.textContent).toContain(row.title);
  const tile = title.closest("li");
  if (!tile) throw new Error("Missing card");
  return { open, card, title, item: within(tile) };
}

it("puts the current phase first without repeating Running or clipping a long title", () => {
  const { item, title } = show(
    task(
      1,
      "Check the export for files with long names and spaces in the destination folder",
      {
        status: "in_progress",
        run: { active: true, startedAt: 1000 },
        phases: [
          { name: "execute", done: true, now: false },
          { name: "review", done: false, now: true },
        ],
        agent: { name: "oak", provider: "codex", model: "gpt-5" },
      },
    ),
  );
  expect(title.className).not.toMatch(/truncate|line-clamp/);
  expect(
    item.getByText("Review").closest("li")?.getAttribute("aria-current"),
  ).toBe("step");
  expect(
    item.getByText("Review").classList.contains("text-(--status-phase)"),
  ).toBe(true);
  expect(item.queryByText("Execute")).toBeNull();
  expect(item.queryByText("Running")).toBeNull();
  expect(item.getByText(/oak · codex · gpt-5/i)).toBeTruthy();
  expect(item.getByText("for 3:00")).toBeTruthy();
  expect(item.getByText("Alpha")).toBeTruthy();
});

it("lets the current step size itself in the wrapping row after a run ends", () => {
  const { item, title } = show(
    task(1, "Export lists", {
      status: "in_progress",
      phases: [{ name: "execute", done: false, now: true }],
      run: {
        active: false,
        startedAt: 1000,
        endedAt: 60000,
        progress: "Old run",
      },
      agent: { name: "oak", provider: "codex", model: "gpt-5" },
      updatedAt: 60000,
    }),
  );
  const steps = item.getByRole("list", { name: "Progress" });
  expect(steps.classList.contains("@container")).toBe(false);
  expect(steps.parentElement?.classList.contains("flex-wrap")).toBe(true);
  expect(steps.textContent).toBe("Execute current");
  expect(
    document
      .getElementById(title.getAttribute("aria-describedby") ?? "")
      ?.contains(steps),
  ).toBe(true);
  expect(item.queryByText(/In progress|Running|Old run/)).toBeNull();
  expect(item.getByText(/oak · codex · gpt-5/i)).toBeTruthy();
  expect(item.getByText("2 min ago")).toBeTruthy();
});

it.each([
  ["waiting", undefined, "Waiting"],
  ["in_progress", "quiet", "Quiet"],
  ["in_progress", "stopped", "Stopped"],
  ["in_progress", "exited", "Exited"],
  ["in_progress", "failed", "Failed"],
  ["in_progress", "review", "Ready for review"],
] as const)("keeps %s / %s beside the phase", (status, attention, label) => {
  const { item } = show(
    task(1, "Export", {
      status,
      attention,
      phases: [{ name: "test", done: false, now: true }],
    }),
  );
  expect(item.getByText("Test")).toBeTruthy();
  expect(item.getByText(label)).toBeTruthy();
});

it("keeps the fallback status when no phase is current", () => {
  const { item } = show(
    task(1, "Export", {
      status: "in_progress",
      phases: [{ name: "execute", done: true, now: false }],
    }),
  );
  expect(item.queryByRole("list", { name: "Progress" })).toBeNull();
  expect(item.getByText("In progress")).toBeTruthy();
});

it("opens a real question and its impact for review without acting on the recommendation", () => {
  const question = "Include archived lists?";
  const { item, open, title, card } = show(
    task(7, "Export lists as CSV", {
      status: "needs_you",
      attention: "asked",
      note: "Archived records will be included in every export.",
      decision: {
        revision: 3,
        question,
        choices: ["Include", "Skip"],
        recommended: "Include",
        confirm: true,
      },
    }),
  );
  expect(item.getByText(question)).toBeTruthy();
  expect(item.getByText(/Archived records/)).toBeTruthy();
  expect(item.queryByText("Include")).toBeNull();
  expect(
    item.getByRole("button", {
      name: "Review options for Export lists as CSV",
    }),
  ).toBe(title);
  fireEvent.click(item.getByText("Review options"));
  expect(open.mock.calls).toEqual([[card]]);
});

it("keeps a new request actionable when an older question already has an answer", () => {
  const { item } = show(
    task(1, "Publish", {
      status: "needs_you",
      attention: "approval",
      note: "Review the additional worker",
      decision: {
        revision: 1,
        question: "Keep the draft?",
        choices: ["Yes", "No"],
        confirm: false,
        answer: "Yes",
      },
    }),
  );
  expect(item.queryByText("Keep the draft?")).toBeNull();
  expect(item.getByText("Waiting for approval")).toBeTruthy();
  expect(item.getByText("Review request")).toBeTruthy();
});

it("keeps failures in Working and leaves empty Needs you neutral", () => {
  const { item } = show(
    task(3, "Build", {
      status: "waiting",
      attention: "failed",
      note: "Compiler failed",
    }),
  );
  expect(item.getByText("Failed")).toBeTruthy();
  expect(item.getByText("Compiler failed")).toBeTruthy();
  expect(screen.getByRole("region", { name: "Working" })).toBeTruthy();
  render(() => (
    <BoardColumn
      column={COLUMNS[2]}
      cards={[]}
      current
      showSpace={false}
      now={0}
      minute={0}
      view={{ limit: 0, top: 0 }}
      ready
      open={vi.fn()}
    />
  ));
  const empty = screen.getByRole("region", { name: "Needs you" });
  expect(empty.className).not.toMatch(/amber|decision/);
  expect(within(empty).getByRole("heading").className).not.toMatch(
    /amber|decision/,
  );
  expect(within(empty).getByText("Nothing needs you.")).toBeTruthy();
});

it("separates a retained worktree from the test verdict and never infers success from Done", () => {
  const { item } = show(
    task(1, "Export CSV", {
      status: "done",
      checked: true,
      checkout: {
        task: 2,
        path: "/repo/feature",
        branch: "feature",
        base: null,
        integrationRef: null,
        dirty: false,
        state: "bound",
        history: [
          {
            reason: "The task is still open.",
            removed: false,
            branchKept: true,
            tip: "abc",
            at: 1000,
          },
        ],
      },
    }),
  );
  expect(item.getByText("Tests not checked")).toBeTruthy();
  expect(item.getByText(/Worktree retained for task #2/)).toBeTruthy();
  expect(item.queryByText(/passed|still open/i)).toBeNull();
});

it.each([
  [{ testOutcome: "passed" }, "Tests passed", false, false],
  [
    { reviewResult: "passed" },
    "Review passed · Tests not checked",
    false,
    false,
  ],
  [
    { testPolicy: "investigation", testOutcome: "untested" },
    "Untested",
    false,
    false,
  ],
  [
    { testPolicy: "not_applicable", testOutcome: "not_applicable" },
    "Not applicable",
    false,
    false,
  ],
  [
    { testOutcome: "passed", testCounts: { passed: 0, total: 0 } },
    "Tests not checked",
    false,
    false,
  ],
  [
    { combined: true, testPolicy: "must_pass" },
    "Tests not checked",
    false,
    false,
  ],
  [
    {
      combined: true,
      testOutcome: "failed",
      testCounts: { passed: 2, total: 3 },
    },
    "Failed (2/3)",
    false,
    true,
  ],
  [
    { combined: true, reviewResult: "failed" },
    "Review failed · Tests not checked",
    false,
    true,
  ],
  [
    { combined: true, reviewResult: "unchecked" },
    "Review incomplete · Tests not checked",
    false,
    false,
  ],
  [
    {
      combined: true,
      reviewResult: "passed",
      testCounts: { passed: 12, total: 12 },
      testOutcome: "passed",
    },
    "Review passed · 12/12 tests passed",
    true,
    false,
  ],
] as const)(
  "reports only the evidence present in %j",
  (more, text, passed, failed) => {
    const { title } = show(task(1, "Export", { status: "done", ...more }));
    const evidence = title
      .closest("li")
      ?.querySelectorAll("[data-task-evidence]");
    expect(evidence).toHaveLength(1);
    expect(evidence?.[0].textContent).toContain(text);
    expect(!!evidence?.[0].querySelector('[class*="emerald"]')).toBe(passed);
    expect(!!evidence?.[0].querySelector(".text-destructive")).toBe(failed);
  },
);

it("keeps a pending decision visible even without a separate attention field", () => {
  const { item } = show(
    task(1, "Export", {
      status: "needs_you",
      decision: {
        question: "Start export?",
        revision: 4,
        choices: ["Start", "Change"],
        confirm: false,
      },
    }),
  );
  expect(screen.getByRole("region", { name: "Needs you" })).toBeTruthy();
  expect(item.getByText("Start export?")).toBeTruthy();
});

it("reports both a successful test run and a negative review without a success accent", () => {
  const { item } = show(
    task(5, "Validate the merge", {
      status: "waiting",
      combined: true,
      reviewResult: "failed",
      testPolicy: "must_pass",
      testCounts: { passed: 3, total: 3 },
      testOutcome: "passed",
    }),
  );
  expect(item.getByText("Combined · Tests must pass")).toBeTruthy();
  const verdict = item.getByText("· 3/3 tests passed");
  expect(item.getByText("· Review failed").className).toContain("destructive");
  expect(verdict.className).not.toContain("emerald");
});

it("counts only unanswered rows on one review target", () => {
  const row = {
    id: "a",
    revision: 3,
    question: "File name?",
    multiple: false,
    allowText: true,
    choices: [],
  };
  const { item, open, card } = show(
    task(9, "Export", {
      status: "needs_you",
      attention: "asked",
      decision: {
        revision: 3,
        question: "Export options?",
        choices: [],
        confirm: false,
        questions: [
          { ...row, answer: { selected: [], text: "Report" } },
          { ...row, id: "b", question: "Folder?" },
        ],
      },
    }),
  );
  expect(item.getByText("1 question left")).toBeTruthy();
  fireEvent.click(item.getByText("Review options"));
  expect(open).toHaveBeenCalledExactlyOnceWith(card);
});

it("distinguishes a stopped last run from ongoing work without borrowing its progress", () => {
  const { item } = show(
    task(1, "Export", {
      status: "waiting",
      attention: "stopped",
      activeRuns: 1,
      agent: { name: "oak", provider: "codex" },
      run: {
        active: false,
        startedAt: 1000,
        endedAt: 5000,
        progress: "Old run",
      },
    }),
  );
  expect(item.getByText("Still running")).toBeTruthy();
  expect(item.getByText("Stopped")).toBeTruthy();
  expect(item.getByText(/Last run · oak · codex/i)).toBeTruthy();
  expect(item.queryByText(/Old run|for 3:00/)).toBeNull();
});
