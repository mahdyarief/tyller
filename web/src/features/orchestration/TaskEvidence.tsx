import { cn } from "@/core/utils";
import { createMemo, Show } from "solid-js";
import type { TaskItem, TaskSummary } from "./workerSessionModel";

const POLICY = {
  must_pass: "Tests must pass",
  investigation: "Investigation",
  not_applicable: "Tests do not apply",
};
const REVIEW = {
  passed: "Review passed",
  failed: "Review failed",
  unchecked: "Review incomplete",
};
const SUCCESS = "font-medium text-emerald-800 dark:text-emerald-300";
const FAILURE = "font-medium text-destructive";

type Result = Pick<TaskItem, "testOutcome" | "testCounts">;
function tests({ testOutcome, testCounts }: Result, withdrawn = false) {
  const passed = testCounts?.passed ?? 0;
  const total = testCounts?.total ?? 0;
  const counts = total > 0 ? ` (${passed}/${total})` : "";
  if (testOutcome === "failed" || passed < total)
    return { text: `Failed${counts}`, tone: FAILURE };
  if (testOutcome === "not_applicable") return { text: "Not applicable" };
  if (testOutcome === "untested") return { text: "Untested" };
  if (total > 0 && passed === total)
    return { text: `${passed}/${total} tests passed`, tone: SUCCESS };
  if (withdrawn) return { text: "Previous tests no longer current" };
  return { text: "Not checked" };
}

export function summaryTests(summary: TaskSummary, task: TaskItem) {
  const testOutcome = task.testOutcome ?? summary.testOutcome;
  const { passed, total, testedBy } = summary;
  const result = tests({ testOutcome, testCounts: summary });
  if (testOutcome === "untested" || testOutcome === "not_applicable")
    return result;
  const by = testedBy ?? "the Coordinator";
  if (!total) return result;
  const label = `${passed} of ${total} passed, run by ${by}`;
  return {
    ...result,
    text: testOutcome === "failed" ? `Failed · ${label}` : label,
  };
}

type Seen = { space?: string; id: number; tests: boolean; review: boolean };

/** A combined check can disappear when the host retires an earlier result. */
export function TaskEvidence(props: { task: TaskItem; space?: string }) {
  const seen = createMemo((last: Seen | undefined): Seen => {
    const { id, combined, testCounts, reviewResult } = props.task;
    const space = props.space;
    const same =
      space !== undefined &&
      combined &&
      last?.space === space &&
      last.id === id;
    return {
      id,
      space,
      tests: !!testCounts?.total || !!(same && last?.tests),
      review: !!reviewResult || !!(same && last?.review),
    };
  });
  const result = createMemo(() => {
    const task = props.task;
    return tests(
      {
        testOutcome: task.testOutcome ?? task.summary?.testOutcome,
        testCounts: task.testCounts ?? task.summary ?? undefined,
      },
      seen().tests,
    );
  });
  const policy = createMemo(() => {
    const { combined, testPolicy } = props.task;
    return [combined && "Combined", testPolicy && POLICY[testPolicy]]
      .filter(Boolean)
      .join(" · ");
  });
  const visible = () => {
    const t = props.task;
    return (
      t.status === "done" ||
      t.testPolicy ||
      t.combined ||
      t.reviewResult ||
      t.testOutcome ||
      t.testCounts ||
      t.summary
    );
  };
  return (
    <Show when={visible()}>
      <p data-task-evidence class="min-w-0 text-xs text-koma-dim wrap-anywhere">
        {policy()}
        <Show
          when={props.task.reviewResult}
          fallback={
            <Show when={seen().review}>
              <span> · Previous review no longer current</span>
            </Show>
          }
        >
          {(review) => (
            <span class={cn(review() === "failed" && FAILURE)}>
              {policy() && " · "}
              {REVIEW[review()]}
            </span>
          )}
        </Show>
        <span class={result().tone}>
          {(policy() || props.task.reviewResult || seen().review) && " · "}
          {result().text}
        </span>
      </p>
    </Show>
  );
}
