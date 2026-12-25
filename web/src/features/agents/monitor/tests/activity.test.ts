import { expect, it } from "vitest";
import {
  foldActivity,
  groupByTab,
  stateText,
  type ActivityRow,
} from "../activity";

const row = (over: Partial<ActivityRow> = {}): ActivityRow => ({
  tabId: 1,
  leafId: 7,
  title: "Tab 1",
  name: "Claude Code",
  status: "working",
  ...over,
});

it.each([
  ["starting", "Starting"],
  ["working", "Running"],
  ["spawning", "Running"],
  ["running", "Running"],
  ["manual", "Running"],
  ["quiet", "Quiet"],
  ["idle", "Idle"],
  ["needs-input", "Needs you"],
  ["needs-approval", "Needs you"],
  ["needs-review", "Needs you"],
  ["attention", "Needs you"],
  ["question", "Needs you"],
  ["waiting_paste", "Needs you"],
  ["reviewing", "In review"],
  ["reported", "Reported"],
  ["done", "Done"],
  ["finished", "Done"],
  ["complete", "Done"],
  ["error", "Failed"],
  ["failed", "Failed"],
  ["exited", "Ended"],
  ["ended", "Ended"],
  // Never "unknown": all that is known is that it runs.
  ["unknown", "Running"],
  ["made-up", "Running"],
])("says %s as %s", (status, text) => {
  expect(stateText(status)).toBe(text);
});

it("keeps the previous entry on an out-of-order or duplicate replay", () => {
  let state = foldActivity(undefined, "here", [
    row({ status: "done", updatedAt: 200 }),
  ], new Set([1]));
  state = foldActivity(state, "here", [row({ status: "working", updatedAt: 100 })], new Set([1]));
  expect(state.leaves["1:7"].raw).toBe("done");
  expect(state.leaves["1:7"].updatedAt).toBe(200);
  state = foldActivity(state, "here", [row({ status: "done", updatedAt: 200 })], new Set([1]));
  expect(state.leaves["1:7"].raw).toBe("done");
});

it("clears leaves missing from the snapshot and resets on workspace change", () => {
  let state = foldActivity(undefined, "here", [row(), row({ leafId: 8 })], new Set([1]));
  state = foldActivity(state, "here", [], new Set());
  expect(state.leaves).toEqual({});
  state = foldActivity(state, "other", [row({ tabId: 2, leafId: 9 })], new Set([2]));
  expect(state.spaceId).toBe("other");
  expect(Object.keys(state.leaves)).toEqual(["2:9"]);
});

it("keeps an inactive pane while its tab is open, drops it with the tab", () => {
  let state = foldActivity(undefined, "here", [row()], new Set([1]));
  state = foldActivity(state, "here", [], new Set([1]));
  expect(state.leaves["1:7"]?.raw).toBe("working");
  state = foldActivity(state, "here", [], new Set());
  expect(state.leaves).toEqual({});
});

it("drops leaves without a leaf id and groups rows by tab in order", () => {
  const state = foldActivity(undefined, "here", [
    row(),
    row({ tabId: 2, leafId: 9, title: "Tab 2", name: "Codex" }),
  ], new Set([1, 2]));
  expect(state.leaves["1:undefined"]).toBeUndefined();
  const groups = groupByTab(
    [
      row(),
      row({ tabId: 2, leafId: 9, title: "Tab 2", name: "Codex" }),
      row({ tabId: 1, leafId: 8, name: "Gemini" }),
    ],
    state,
  );
  expect(groups.map((g) => [g.tabId, g.leaves.length])).toEqual([
    [1, 2],
    [2, 1],
  ]);
  expect(groups[0].leaves[0].activity?.raw).toBe("working");
  expect(groups[0].leaves[1].activity).toBeUndefined();
  expect(groups[1].leaves[0].activity?.raw).toBe("working");
});
