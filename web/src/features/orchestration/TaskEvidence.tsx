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

// Live Board rows may supply a verdict without a summary. Combined checks
// belong to the current integration, independently of the old task summary.
function tests(task: TaskItem, withdrawn = false, detail?: TaskSummary) {
  const summary = task.combined ? undefined : (detail ?? task.summary);
  const counts = task.testCounts ?? summary;
  const outcome = task.testOutcome ?? summary?.testOutcome;
  const passed = counts?.passed ?? 0;
  const total = counts?.total ?? 0;
  const failed = outcome === "failed" || passed < total;
  // An older passing summary cannot explain a new failure.
  if (failed && passed >= total) return { text: "Tests failed", tone: FAILURE };
  if (!failed) {
    if (outcome === "not_applicable") return { text: "Not applicable" };
    if (outcome === "untested") return { text: "Untested" };
  }
  if (total > 0 && passed <= total) {
    const reviewed =
      task.reviewResult === "passed" || (!task.combined && !task.reviewResult);
    const success = reviewed ? SUCCESS : undefined;
    const tone = failed ? FAILURE : success;
    if (detail && counts === detail) {
      const label = `${passed} of ${total} passed, run by ${detail.testedBy ?? "the Coordinator"}`;
      return { text: outcome === "failed" ? `Failed · ${label}` : label, tone };
    }
    const numbers = `${passed}/${total}`;
    return {
      text: failed ? `Failed (${numbers})` : `${numbers} tests passed`,
      tone,
    };
  }
  if (!counts && !task.combined && outcome === "passed")
    return { text: "Tests passed" };
  if (withdrawn) return { text: "Previous tests no longer current" };
  return { text: "Not checked" };
}

export function summaryTests(summary: TaskSummary, task: TaskItem) {
  return tests(task, false, summary);
}

type Seen = {
  space?: string;
  combined?: boolean;
  id: number;
  tests: boolean;
  review: boolean;
};

/** A combined check can disappear when the host retires an earlier result. */
export function TaskEvidence(props: {
  task: TaskItem;
  space?: string;
  outdated?: boolean;
}) {
  const seen = createMemo((last: Seen | undefined): Seen => {
    const { id, combined, testCounts, reviewResult } = props.task;
    const space = props.space;
    const same =
      space !== undefined &&
      combined &&
      last?.combined &&
      last?.space === space &&
      last.id === id;
    return {
      id,
      space,
      combined,
      tests: testCounts ? testCounts.total > 0 : !!(same && last?.tests),
      review: reviewResult
        ? reviewResult !== "unchecked"
        : !!(same && last?.review),
    };
  });
  const result = createMemo(() =>
    tests(props.task, seen().tests && !props.task.testCounts),
  );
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
        {props.outdated && "Last known result · "}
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
        <span
          class={cn(
            (!props.outdated || result().tone === FAILURE) && result().tone,
          )}
        >
          {(policy() || props.task.reviewResult || seen().review) && " · "}
          {result().text}
        </span>
      </p>
    </Show>
  );
}
