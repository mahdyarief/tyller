import { expect, it } from "vitest";
import { canRead, pullRows, pullSummary } from "../taskChecks";

const repo = "github.com/team/demo";
const url = `https://${repo}/pull/12`;
const task = {
  id: 3,
  revision: 2,
  status: "waiting",
  links: [
    "#12",
    url,
    "#13",
    "https://github.com/team/other/pull/12",
    "abcdef123",
  ],
};
const merged = {
  task: 3,
  link: "#13",
  number: 13,
  state: "merged",
  at: 50,
  head: "deadbeef",
  checks: null,
} as const;
const open = {
  ...merged,
  link: url,
  number: 12,
  state: "open",
  at: 42,
  checks: "passed",
} as const;
const wake = { pullRepo: repo, canWait: true, canReadPull: true };
it.each([true, false])(
  "deduplicates local aliases, never lets a merged PR replace the open one, reverse=%s",
  (reverse) => {
    const seen = reverse ? [merged, open] : [open, merged];
    const rows = pullRows([task], seen, wake);
    expect(rows.map((r) => r.seen?.state)).toEqual([
      "open",
      "merged",
      undefined,
    ]);
    expect(rows[0].link).toBe(url);
    expect(rows.map((r) => canRead(r, wake))).toEqual([true, true, false]);
    expect(rows[2].foreign).toBe(true);
  },
);
it("rejects obsolete repository readings, removed links and results from other tasks", () => {
  const read = {
    ...open,
    attemptedAt: 44,
    lastSuccess: 42,
    stale: true,
    repo: "github.com/team/old",
  };
  const rows = pullRows(
    [task],
    [open, { ...merged, task: 44 }, { ...open, link: "#9", number: 9 }],
    { ...wake, pullReads: [read] },
  );
  expect(rows.every((row) => !row.seen && !row.read)).toBe(true);
});
it("preserves the previous head on failure, without calling a closed PR merged", () => {
  const read = { ...open, attemptedAt: 44, lastSuccess: 42, stale: true, repo };
  const rows = pullRows([task], [open, { ...merged, state: "closed" }], {
    ...wake,
    pullReads: [read],
  });
  expect(rows[0].seen?.at).toBe(42);
  expect(pullSummary(rows[0])).toMatch(/out of date/);
  expect(pullSummary(rows[1])).toMatch(/without merging/);
});
