import type { BoardTask } from "./boardRequests";

const policies = {
  must_pass: "Tests must pass",
  investigation: "Investigation",
  not_applicable: "Tests do not apply",
};

const reviews = {
  passed: "Review passed",
  failed: "Review failed",
  unchecked: "Review incomplete",
};

function testResult(task: BoardTask) {
  const outcome = task.testOutcome ?? task.summary?.testOutcome;
  const counts = task.testCounts ?? task.summary;
  const numbers =
    counts && counts.total > 0 ? `${counts.passed}/${counts.total}` : "";
  if (outcome === "failed" || (counts && counts.passed < counts.total)) {
    return {
      failed: true,
      text: numbers ? `Tests failed (${numbers} passed)` : "Tests failed",
    };
  }
  if (outcome === "untested") return { text: "Untested" };
  if (outcome === "not_applicable" || task.testPolicy === "not_applicable") {
    return { text: "Not applicable" };
  }
  if (numbers && counts && counts.passed === counts.total) {
    return { passed: true, text: `${numbers} tests passed` };
  }
  if (!counts && !task.combined && outcome === "passed") {
    return { passed: true, text: "Tests passed" };
  }
  return { text: "Not checked" };
}

/** Live board rows can carry only a verdict. Archived rows may carry a summary.
 * Neither the Done column, a checked phase nor a worktree is test evidence. */
export function cardEvidence(task: BoardTask) {
  const policy = task.testPolicy && policies[task.testPolicy];
  const review = task.reviewResult;
  const required = [task.combined && "Combined", policy]
    .filter(Boolean)
    .join(" · ");
  if (
    !required &&
    !review &&
    !task.testOutcome &&
    !task.testCounts &&
    !task.summary &&
    task.status !== "done"
  )
    return;
  const tests = testResult(task);
  const reviewed = review === "passed" || (!task.combined && !review);
  return {
    required,
    text: [review && reviews[review], tests.text].filter(Boolean).join(" · "),
    failed: !!tests.failed || review === "failed",
    passed: !!tests.passed && reviewed,
  };
}
