export type TestOutcome = "passed" | "failed" | "untested" | "not_applicable";

export type TaskSummary = {
  testOutcome?: TestOutcome;
  done: string;
  /** How, one per part of the plan. */
  parts: string[];
  files: string[];
  passed: number;
  total: number;
  unchecked: string;
  /** The worker that ran the tests, else the Coordinator did. */
  testedBy?: string;
};
