import type { DiffLine_Serialize, TurnView_Serialize } from "@/core/commands";
import { expect, it } from "vitest";
import { commentTarget, commentText, type ReviewAgent } from "../model";

const turn: TurnView_Serialize = {
  id: 1,
  agent: "claude",
  pane: 7,
  startedAt: 0,
  endedAt: 1,
  running: false,
  openEnded: false,
  files: 1,
  others: [],
};
const claude: ReviewAgent = {
  tabId: 3,
  pane: 7,
  title: "work",
  status: "idle",
  provider: "claude",
};
const line = (
  kind: DiffLine_Serialize["kind"],
  text: string,
): DiffLine_Serialize => ({
  kind,
  text,
  oldLine: 4,
  newLine: 9,
  noNewline: false,
});

it("sends a comment only to the agent of that turn, and never while it asks", () => {
  expect(commentTarget(turn, [claude])).toEqual({ agent: claude });
  expect(
    commentTarget(turn, [{ ...claude, status: "working" }]),
  ).toHaveProperty("agent");
  for (const status of [
    "needs-input",
    "needs-approval",
    "attention",
    "question",
  ])
    expect(commentTarget(turn, [{ ...claude, status }])).toEqual({
      reason: "Claude Code is asking you something. Answer it first.",
    });
  for (const other of [
    { ...claude, provider: "codex" },
    { ...claude, provider: undefined },
    { ...claude, pane: 8 },
  ])
    expect(commentTarget(turn, [other])).toHaveProperty("reason");
  expect(commentTarget(undefined, [claude])).toHaveProperty("reason");
});

it("never types into Freebuff", () => {
  expect(
    commentTarget({ ...turn, agent: "freebuff" }, [
      { ...claude, provider: "freebuff" },
    ]),
  ).toEqual({ reason: "Tyller never types into Freebuff." });
});

it("names the place and the line in a comment", () => {
  const draft = { path: "src/a.ts", key: "" };
  expect(
    commentText({ ...draft, line: line("add", "  const x = 1;\r") }, " why? "),
  ).toBe("src/a.ts:9\n> const x = 1;\nwhy?");
  expect(commentText({ ...draft, line: line("remove", "") }, "keep")).toBe(
    "src/a.ts:4 (removed line)\nkeep",
  );
});
