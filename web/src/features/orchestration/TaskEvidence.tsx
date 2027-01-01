import { cn } from "@/core/utils";
import { createMemo, Show } from "solid-js";
import type { TaskSummary } from "./taskSummary";
import type { TaskItem } from "./workerSessionModel";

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
const SUCCESS = "font-medium text-(--status-emerald)";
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
  return { text: detail ? "Not checked" : "Tests not checked" };
}

export function summaryTests(summary: TaskSummary, task: TaskItem) {
  return tests(task, false, summary);
}

type Seen = {
  space?: string;
  combined?: boolean;
  id: number;
  createdAt?: number;
  revision: number;
  testsAt?: number;
  reviewAt?: number;
};

/** Whether a task has a result, check or review to show. */
export const hasEvidence = (t: TaskItem) =>
  !!(
    t.status === "done" ||
    t.testPolicy ||
    t.combined ||
    t.reviewResult ||
    t.testOutcome ||
    t.testCounts ||
    t.summary
  );

/** A combined check can disappear when the host retires an earlier result. */
export function TaskEvidence(props: {
  task: TaskItem;
  space?: string;
  outdated?: boolean;
}) {
  const seen = createMemo((last: Seen | undefined): Seen => {
    const { id, combined, createdAt, revision, testCounts, reviewResult } =
      props.task;
    const space = props.space;
    const same =
      space !== undefined &&
      combined &&
      last?.combined &&
      last.space === space &&
      last.id === id &&
      revision >= last.revision &&
      (createdAt === undefined ||
        last.createdAt === undefined ||
        createdAt === last.createdAt);
    const previous = same ? last : undefined;
    // A partial reply at the same revision cannot establish withdrawal.
    const testsAt = testCounts ? revision : previous?.testsAt;
    const reviewAt = reviewResult ? revision : previous?.reviewAt;
    return {
      id,
      space,
      combined,
      revision,
      createdAt: createdAt ?? previous?.createdAt,
      testsAt: testCounts?.total === 0 ? undefined : testsAt,
      reviewAt: reviewResult === "unchecked" ? undefined : reviewAt,
    };
  });
  const withdrawn = (at?: number) => at !== undefined && seen().revision > at;
  const result = createMemo(() => tests(props.task, withdrawn(seen().testsAt)));
  const reviewWithdrawn = () => withdrawn(seen().reviewAt);
  const policy = createMemo(() => {
    const { combined, testPolicy } = props.task;
    return [combined && "Combined", testPolicy && POLICY[testPolicy]]
      .filter(Boolean)
      .join(" · ");
  });
  return (
    <Show when={hasEvidence(props.task)}>
      <p data-task-evidence class="min-w-0 text-xs text-koma-dim wrap-anywhere">
        {props.outdated && "Last known result · "}
        {policy()}
        <Show
          when={props.task.reviewResult}
          fallback={
            <Show when={reviewWithdrawn()}>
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
          {(policy() || props.task.reviewResult || reviewWithdrawn()) && " · "}
          {result().text}
        </span>
      </p>
    </Show>
  );
}
