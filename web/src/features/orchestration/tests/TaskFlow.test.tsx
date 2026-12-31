import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { ClampedText } from "../ClampedText";
import { TaskPhases } from "../TaskFlow";
import { TaskItemRow } from "../TaskItemRow";
import type { TaskItem, WorkerResult, WorkerSession } from "../WorkerPanel";
import type { PhaseName, TaskPhase } from "../workerSessionModel";

afterEach(cleanup);

const NAMES: PhaseName[] = ["plan", "execute", "review", "test"];
/** The phases with this one current; none is current once all are over. */
const at = (now?: PhaseName, names = NAMES): TaskPhase[] => {
  const place = now ? names.indexOf(now) : names.length;
  return names.map((name, i) => ({ name, done: i < place, now: name === now }));
};
const plan = {
  goal: "Export as CSV",
  verify: "Open the file",
  parts: [
    { work: "Write the export", worker: "oak", files: "src/export.rs" },
    { work: "Add the button", worker: "elm", files: "web/Export.tsx" },
  ],
};
const summary = {
  done: "The export works",
  parts: ["Streams rows", "Reuses the menu"],
  files: ["src/export.rs"],
  passed: 11,
  total: 12,
  unchecked: "Files above 1 GB",
  testedBy: "fir",
};

function row(change: Partial<TaskItem>, catalog: WorkerResult = {}) {
  const [opened, setOpened] = createSignal(false);
  const session = {
    worktreeRoot: () => undefined,
    props: {},
    scope: { spaceId: "s", activationEpoch: 1 },
    catalog: () => catalog,
    runs: () => catalog.runs ?? [],
    busy: () => false,
    continuing: () => undefined,
    confirmStop: () => undefined,
  } as unknown as WorkerSession;
  const [task, update] = createSignal<TaskItem>({
    id: 1,
    title: "Export",
    revision: 1,
    runs: [],
    status: "in_progress",
    ...change,
  });
  const view = render(() => (
    <TaskItemRow
      task={task()}
      session={session}
      now={100}
      opened={opened()}
      onOpen={vi.fn()}
      onToggleOpened={() => setOpened((value) => !value)}
    />
  ));
  flush();
  const card = view.getByRole("article");
  const open = () => {
    fireEvent.click(
      within(card).getByRole("button", { name: "Export", expanded: false }),
    );
    flush();
  };
  return { ...within(card), card, open, update };
}
const line = (view: ReturnType<typeof row>) =>
  view
    .getAllByRole("listitem")
    .map(
      (item) =>
        `${item.textContent}${item.getAttribute("aria-current") ? "*" : ""}`,
    );

it.each([
  [
    "plan",
    ["Plan current*", "Execute to come", "Review to come", "Test to come"],
  ],
  [
    "execute",
    ["Plan done", "Execute current*", "Review to come", "Test to come"],
  ],
  ["review", ["Plan done", "Execute done", "Review current*", "Test to come"]],
  ["test", ["Plan done", "Execute done", "Review done", "Test current*"]],
  [undefined, ["Plan done", "Execute done", "Review done", "Test done"]],
] as const)(
  "marks one phase and ticks those before it: %s",
  (now, expected) => {
    const view = row({ phases: at(now) });
    expect(view.getByRole("list", { name: "Progress" })).toBeTruthy();
    expect(line(view)).toEqual(expected);
  },
);

it("shows only the phases of a fix, and none on a question or an old task", () => {
  expect(line(row({ phases: at("test", ["execute", "test"]) }))).toEqual([
    "Execute done",
    "Test current*",
  ]);
  cleanup();
  for (const phases of [undefined, []]) {
    expect(row({ phases }).queryByRole("list")).toBeNull();
    cleanup();
  }
});

it("shows the plan with its parts on the open task", () => {
  const view = row({ phases: at("execute"), plan });
  expect(view.queryByText("Export as CSV")).toBeNull();
  view.open();
  const fold = view.getByText("Plan · 2 parts").closest("details")!;
  expect(fold.open).toBe(true);
  for (const text of [
    "Export as CSV",
    "Add the button",
    "web/Export.tsx",
    "Open the file",
  ])
    expect(within(fold).getByText(text)).toBeTruthy();
  expect(within(fold).getByText(/^elm/)).toBeTruthy();
});

it("puts a plan that waits for approval into its question", () => {
  const view = row({
    phases: at("plan"),
    plan: { ...plan, approved: false },
    doneMeans: "It opens in a spreadsheet",
    status: "needs_you",
    decision: {
      revision: 1,
      question: "Should the work start with this plan?",
      choices: ["Start with this plan", "Change the plan"],
      recommended: "Start with this plan",
      confirm: false,
    },
  });
  const question = within(view.getByRole("region", { name: "Needs you" }));
  for (const text of [
    "Export as CSV",
    "Write the export",
    "It opens in a spreadsheet",
  ])
    expect(question.getByText(text)).toBeTruthy();
  expect(
    question.getByRole("button", { name: /^Start with this plan/ }),
  ).toBeTruthy();
  view.open();
  expect(view.queryByText("Plan · 2 parts")).toBeNull();
});

it("puts the summary on top of the finished task and folds the rest", () => {
  const view = row(
    { phases: at(), plan, summary, status: "done", runs: ["r"] },
    {
      runs: [
        {
          runId: "r",
          tabName: "fir",
          status: "reported",
          revision: 1,
          canTakeover: false,
          report: "Long report",
        },
      ],
    },
  );
  expect(view.queryByRole("region", { name: "Summary" })).toBeNull();
  view.open();
  const shown = view.getByRole("region", { name: "Summary" });
  const text = within(shown);
  expect(text.getByText("The export works")).toBeTruthy();
  expect(text.getByText("11 of 12 passed, run by fir").className).toContain(
    "destructive",
  );
  expect(text.getByText("Files above 1 GB")).toBeTruthy();
  const how = text.getByText("How it was done · 2 parts").closest("details")!;
  expect(how.open).toBe(false);
  expect(
    within(how).getByText("Reuses the menu").parentElement?.textContent,
  ).toContain("Add the button");
  expect(text.getByText("1 file changed").closest("details")?.open).toBe(false);
  const report = view.getByText("Long report");
  expect(report.closest("details")?.open).toBe(false);
  expect(
    shown.compareDocumentPosition(report) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
});

it("does not claim verification for zero tests or repeat the result above", () => {
  const own = { ...summary, passed: 0, total: 0, testedBy: undefined };
  const view = row({
    phases: at(),
    summary: own,
    note: own.done,
    status: "done",
    setBy: "agent",
  });
  view.open();
  expect(view.card.querySelector("[data-task-evidence]")?.textContent).toBe(
    "Tests not checked",
  );
  const detail = within(view.getByRole("region", { name: "Summary" }));
  expect(detail.getByText("Tests").nextElementSibling?.textContent).toBe(
    "Not checked",
  );
  expect(view.queryByText(/checked by the Coordinator/i)).toBeNull();
  expect(view.getAllByText("The export works")).toHaveLength(1);
});

it("shows the policy and keeps failed combined checks visible on a closed disclosure", () => {
  const view = row({
    phases: at("test"),
    combined: true,
    testPolicy: "must_pass",
    testOutcome: "failed",
    testCounts: { passed: 1, total: 2 },
  });
  expect(view.getByText("Combined · Tests must pass")).toBeTruthy();
  expect(view.getByText("· Failed (1/2)").className).toContain("destructive");
});

it("distinguishes untested work from tests that do not apply", () => {
  for (const [testPolicy, testOutcome, label] of [
    ["investigation", "untested", "Untested"],
    ["not_applicable", "not_applicable", "Not applicable"],
  ] as const) {
    const view = row({
      phases: at(),
      status: "done",
      testPolicy,
      testOutcome,
      summary: { ...summary, testOutcome, total: 0, passed: 0 },
    });
    view.open();
    expect(
      within(view.getByRole("region", { name: "Summary" })).getByText(label),
    ).toBeTruthy();
  }
});

it("keeps a negative review visible before another check", () => {
  const view = row({
    phases: at("review"),
    combined: true,
    testPolicy: "must_pass",
    reviewResult: "failed",
  });
  expect(view.getByText("· Review failed").className).toContain("destructive");
});

it("keeps Done independent of absent, failing and passing test evidence without phases", () => {
  for (const [data, label] of [
    [{}, "Tests not checked"],
    [
      { testOutcome: "failed", testCounts: { passed: 0, total: 1 } },
      "Failed (0/1)",
    ],
    [{ summary: { ...summary, passed: 12 } }, "12/12 tests passed"],
    [
      { testOutcome: "passed", testCounts: { passed: 0, total: 0 } },
      "Tests not checked",
    ],
  ] as const) {
    const view = row({ status: "done", ...data });
    expect(view.getByText("Done")).toBeTruthy();
    expect(view.card.querySelector("[data-task-evidence]")?.textContent).toBe(
      label,
    );
    cleanup();
  }
});

it("retires prior combined evidence on a refreshed task without leaking across Spaces", () => {
  const task: TaskItem = {
    id: 3,
    title: "Export",
    revision: 7,
    status: "in_progress",
    combined: true,
    testPolicy: "must_pass",
    phases: at("review"),
  };
  const [space, switchSpace] = createSignal("lists");
  const [current, update] = createSignal<TaskItem>({
    ...task,
    testCounts: { passed: 12, total: 12 },
    testOutcome: "passed",
    reviewResult: "passed",
  });
  const view = render(() => <TaskPhases task={current()} space={space()} />);
  expect(view.container.textContent).toContain("12/12 tests passed");
  update({ ...task, revision: 8 });
  flush();
  expect(view.container.textContent).not.toContain("passed");
  expect(view.container.textContent).toContain(
    "Previous tests no longer current",
  );
  expect(view.container.textContent).toContain(
    "Previous review no longer current",
  );
  switchSpace("different");
  flush();
  expect(view.container.textContent).toContain("Tests not checked");
  expect(view.container.textContent).not.toContain("Previous");
});

it.each([1, 42])(
  "separates a retained checkout for task #%i from the finished result",
  (task) => {
    const path = `/project/${"nested/".repeat(60)}`;
    const view = row({
      status: "done",
      summary,
      checkout: {
        task,
        path,
        branch: "export",
        base: "1234567890",
        integrationRef: "refs/heads/main",
        state: "bound",
        dirty: false,
        history: [
          {
            reason: "Kept worktree. The task is still open.",
            removed: false,
            branchKept: true,
            at: 1,
            tip: "abcdef",
          },
        ],
      },
    });
    expect(view.getByText("Done")).toBeTruthy();
    // The closed card keeps the verdict. The result and the checkout open with it.
    expect(view.card.textContent).toContain("Failed (11/12)");
    expect(view.queryByText("The export works")).toBeNull();
    expect(view.queryByText(/Worktree retained/)).toBeNull();
    view.open();
    expect(view.getByText("The export works")).toBeTruthy();
    const fold = view.getByText(/Worktree retained/).closest("details");
    expect(fold?.open).toBe(false);
    expect(fold?.textContent).toContain(`Task #${task} was open at that time.`);
    expect(fold?.textContent).not.toContain("still open");
    expect(fold?.textContent).toContain("…/nested/nested");
    expect(fold?.querySelector("button")?.getAttribute("aria-label")).toBe(
      `Copy ${path}`,
    );
    expect(view.getByText("View evidence").closest("details")?.open).toBe(
      false,
    );
    view.update((current) => {
      const checkout = current.checkout;
      if (!checkout) throw new Error("Missing checkout");
      return {
        ...current,
        revision: 2,
        checkout: {
          ...checkout,
          history: [
            {
              reason: "Worktree removed.",
              removed: true,
              branchKept: true,
              at: 2,
              tip: "abcdef",
            },
          ],
        },
      };
    });
    flush();
    expect(fold?.querySelector("summary")?.textContent).toContain(
      "Worktree removed",
    );
    expect(fold?.textContent).not.toContain("was open");
    expect(view.getByText("Done")).toBeTruthy();
  },
);

it("keeps a worker inbox question visible alongside the owner's decision", () => {
  const view = row(
    {
      status: "needs_you",
      reason: "question",
      runs: ["r"],
      decision: {
        revision: 2,
        question: "Include archived rows?",
        choices: ["Yes", "No"],
        confirm: false,
      },
    },
    {
      canSetStatus: true,
      runs: [
        {
          runId: "r",
          status: "question",
          questionRevision: 1,
          revision: 3,
          canTakeover: false,
          canSend: true,
          tabName: "oak",
          report: "Which format?",
          choices: ["CSV", "JSON"],
        },
      ],
    },
  );
  expect(view.getByText("Include archived rows?")).toBeTruthy();
  expect(view.getByText("oak: Which format?")).toBeTruthy();
  expect(view.getByRole("button", { name: "CSV" })).toBeTruthy();
  expect(view.getByRole("button", { name: "Yes" })).toBeTruthy();
});

it("updates current evidence in an open row without duplicating the phase or losing focus", () => {
  const old = { ...summary, passed: 12, testOutcome: "passed" as const };
  const view = row({ status: "done", summary: old });
  view.open();
  const trigger = view.getByRole("button", { name: "Export", expanded: true });
  trigger.focus();
  expect(view.card.textContent).toContain("12/12 tests passed");
  view.update((task) => ({ ...task, revision: 2, testOutcome: "failed" }));
  flush();
  expect(view.card.querySelector("[data-task-evidence]")?.textContent).toBe(
    "Tests failed",
  );
  expect(view.card.textContent).not.toContain("passed");
  expect(view.card.textContent).not.toContain("run by fir");
  view.update((task) => ({
    ...task,
    revision: 3,
    combined: true,
    phases: at("test"),
    status: "in_progress",
    testCounts: { passed: 1, total: 4 },
  }));
  flush();
  expect(view.card.querySelectorAll('[aria-current="step"]')).toHaveLength(1);
  expect(view.card.querySelectorAll("[data-task-evidence]")).toHaveLength(1);
  expect(view.card.querySelector("[data-task-evidence]")?.textContent).toBe(
    "Combined · Failed (1/4)",
  );
  expect(document.activeElement).toBe(trigger);
});

it("measures a changed preview again after collapsing an expanded result", () => {
  const [text, update] = createSignal(
    "First line\nSecond line\nThird line\nFourth line",
  );
  const height = vi
    .spyOn(Element.prototype, "scrollHeight", "get")
    .mockReturnValue(200);
  try {
    const view = render(() => <ClampedText text={text()} />);
    fireEvent.click(view.getByRole("button", { name: "Show more" }));
    flush();
    height.mockReturnValue(0);
    update("Short result");
    flush();
    fireEvent.click(view.getByRole("button", { name: "Show less" }));
    flush();
    expect(view.getByText("Short result")).toBeTruthy();
    expect(view.queryByRole("button")).toBeNull();
  } finally {
    height.mockRestore();
  }
});

it.each([
  { revision: 1, createdAt: 1000, space: "a" },
  { revision: 9, createdAt: 2000, space: "a" },
  { revision: 9, createdAt: 1000, space: "b" },
])("forgets previous checks when task #2 is replaced by %j", (next) => {
  const base: TaskItem = {
    id: 2,
    title: "Export",
    revision: 8,
    createdAt: 1000,
    status: "in_progress",
    combined: true,
    phases: at("test"),
  };
  const [current, update] = createSignal<TaskItem>({
    ...base,
    testCounts: { passed: 4, total: 4 },
    reviewResult: "passed",
  });
  const [space, select] = createSignal("a");
  const view = render(() => <TaskPhases task={current()} space={space()} />);
  expect(view.container.textContent).toContain("4/4 tests passed");
  select(next.space);
  update({ ...base, revision: next.revision, createdAt: next.createdAt });
  flush();
  const results = view.container.querySelectorAll("[data-task-evidence]");
  expect(results).toHaveLength(1);
  expect(results[0].textContent).toBe("Combined · Tests not checked");
});

it("waits for a newer revision and remembers creation across partial replies", () => {
  const base: TaskItem = {
    id: 2,
    title: "Export",
    revision: 8,
    status: "in_progress",
    combined: true,
  };
  const [current, update] = createSignal<TaskItem>({
    ...base,
    createdAt: 1000,
    reviewResult: "passed",
    testCounts: { passed: 4, total: 4 },
  });
  const view = render(() => <TaskPhases task={current()} space="work" />);
  update(base);
  flush();
  expect(view.container.textContent).toBe("Combined · Tests not checked");
  update({ ...base, revision: 9 });
  flush();
  expect(view.container.textContent).toBe(
    "Combined · Previous review no longer current · Previous tests no longer current",
  );
  update({ ...base, revision: 10, createdAt: 2000 });
  flush();
  expect(view.container.textContent).toBe("Combined · Tests not checked");
});
