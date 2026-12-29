// @vitest-environment jsdom
import { cleanup, render } from "@solidjs/testing-library";
import { afterEach, expect, it } from "vitest";
import { cardLabel } from "../board/boardState";
import { TaskCard } from "../coordinator-chat/Events";
import { record } from "../coordinator-chat/fixtures";
import { TaskItemRow } from "../TaskItemRow";
import type { FinishedTask, Run, TaskItem, WorkerSession } from "../WorkerPanel";

afterEach(cleanup);
const NOTE = "Reported, coordinator checks it";
const run: Run = { runId: "r", tabId: 7, tabName: "question-ux", provider: "codex", status: "running", revision: 1, canTakeover: false };
const complete: Partial<Run> = { status: "complete", complete: true, free: true, report: "Two files changed" };

function badges(task: Partial<TaskItem>, live?: Partial<Run>, finished?: Partial<FinishedTask>) {
  const item: TaskItem = { id: 2, title: "Fix the page", status: "waiting", setBy: "tyller", revision: 1, runs: ["r"], ...task };
  const session = {
    key: "k", props: {}, scope: { spaceId: "a", activationEpoch: 1 }, busy: () => false,
    runs: () => live ? [{ ...run, ...live }] : [],
    catalog: () => ({ tasks: [item], finished: finished ? [{ taskId: "r", ...finished }] : [] }),
    confirmStop: () => undefined, continuing: () => undefined, worktreeRoot: () => undefined,
  } as unknown as WorkerSession;
  const worker = { kind: "worker", run: "r", task: "2", summary: "" } as const;
  const row = render(() => <TaskItemRow task={item} session={session} now={0} />).container;
  const card = render(() => <TaskCard session={session} row={{ worker, seq: 1, record: record(1, ""), events: [] }} />).container;
  const label = (from: Element) => from.querySelector(".task-pill")?.textContent;
  return { row: label(row), chat: label(card), line: row.querySelector("[data-task-meta]")?.textContent };
}

it.each<[string, string, string | undefined, ...Parameters<typeof badges>]>([
  ["working", "Running", undefined, { status: "in_progress" }, {}],
  ["finished and unreviewed", "Ready for review", "finished", { note: NOTE }, complete],
  ["finished with its tab closed", "Ready for review", "finished", { note: NOTE }, undefined, { state: "done", tabName: "question-ux", provider: "codex" }],
  ["finished, then changed by a person", "Ready for review", "finished", { setBy: "person" }, complete],
  ["failed", "Failed", "failed", { note: "Failed" }, { status: "failed" }],
  ["waiting for the owner's decision", "Needs you", "finished", { status: "needs_you", setBy: "agent" }, complete],
  ["confirmed", "Done", undefined, { status: "done", setBy: "agent" }, complete],
  ["closed without a result", "Canceled", undefined, { status: "canceled", setBy: "person" }, { status: "stopped" }],
])("shows a task that is %s as %s", (_, label, outcome, task, live, finished) => {
  const shown = badges(task, live, finished);
  expect(shown.row).toBe(label);
  expect(shown.chat?.replace("Cancelled", "Canceled")).toBe(label);
  if (outcome) expect(shown.line).toContain(`question-ux · codex · ${outcome} · `);
  else expect(shown.line).not.toContain("finished");
});

it("does not call an unreviewed task done on the board, nor paint it as a success", () => {
  const [label, tone] = cardLabel({ id: 2, title: "Fix the page", status: "waiting", revision: 1, attention: "review" });
  expect(label).toBe("Ready for review");
  expect(tone).not.toContain("emerald");
});
