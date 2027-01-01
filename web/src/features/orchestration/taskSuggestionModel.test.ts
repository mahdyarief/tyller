import { expect, it } from "vitest";
import type { Attention } from "./board/boardRequests";
import { pickSuggestions, rankSuggestions, type SuggestionSource } from "./taskSuggestionModel";

const DAY = 86_400_000;
const NOW = 100 * DAY;

function source(
  id: number,
  status: SuggestionSource["task"]["status"],
  change: Partial<Omit<SuggestionSource, "task">> & { task?: Partial<SuggestionSource["task"]> } = {},
): SuggestionSource {
  const { task, ...rest } = change;
  return {
    space: "A",
    active: false,
    ...rest,
    task: { id, title: `Task ${id}`, status, revision: 1, updatedAt: NOW, ...task },
  };
}
const pick = (sources: SuggestionSource[], dismissed: string[] = []) =>
  pickSuggestions(rankSuggestions(sources, NOW), dismissed);
const ids = (sources: SuggestionSource[], dismissed?: string[]) =>
  pick(sources, dismissed).map((item) => item.task.id);
const old = { task: { updatedAt: NOW - 8 * DAY } };

it("ranks decisions, results, neglected tasks, then one backlog task, three at most", () => {
  const backlog = [source(1, "planned"), source(2, "planned")];
  const neglected = source(3, "in_progress", old);
  const review = source(4, "waiting", { attention: "review" });
  const decision = source(5, "needs_you", { attention: "question" });
  expect(ids([...backlog, neglected, review, decision])).toEqual([5, 4, 3]);
  expect(ids([...backlog, neglected])).toEqual([3, 1]);
  expect(pick([...backlog, neglected]).map((item) => item.why)).toEqual([
    "No change for 8 days",
    "In the backlog, not started",
  ]);
});

it("names one reason for a task that has several", () => {
  expect(pick([source(1, "needs_you", { attention: "approval", ...old })])).toMatchObject([
    { why: "Waits for your approval" },
  ]);
});

it("breaks ties by age, Space and number, whatever the input order", () => {
  const tied = [
    source(2, "needs_you", { attention: "asked" }),
    source(1, "needs_you", { attention: "asked", space: "B" }),
    source(9, "needs_you", { attention: "asked", task: { updatedAt: NOW - 1 } }),
  ];
  expect(ids(tied)).toEqual([9, 2, 1]);
  expect(ids([...tied].reverse())).toEqual([9, 2, 1]);
});

it("keeps the same task number of two Spaces apart", () => {
  const both = [
    source(1, "needs_you", { attention: "asked" }),
    source(1, "needs_you", { attention: "asked", space: "B" }),
  ];
  const [first] = pick(both);
  expect(pick(both, [first.key]).map((item) => item.space)).toEqual(["B"]);
});

it("calls a task neglected from exactly 7 days, and never on a missing or future time", () => {
  const aged = (updatedAt?: number) =>
    ids([source(1, "in_progress", { task: { updatedAt } })]).length;
  expect(aged(NOW - 7 * DAY)).toBe(1);
  expect(aged(NOW - 7 * DAY + 1)).toBe(0);
  expect(aged(NOW + 30 * DAY)).toBe(0);
  expect(aged(undefined)).toBe(0);
});

it("leaves a task alone while a worker is on it, unless it waits for the person", () => {
  expect(ids([
    source(1, "in_progress", { active: true, ...old }),
    source(2, "planned", { active: true }),
  ])).toEqual([]);
  expect(ids([source(3, "needs_you", { active: true, attention: "question" })])).toEqual([3]);
});

it("omits closed tasks, answered decisions and states it does not know", () => {
  const answered = { revision: 1, question: "?", choices: [], confirm: false, answer: "Yes" };
  expect(ids([
    source(1, "done", { attention: "review", ...old }),
    source(2, "canceled", old),
    source(3, "paused" as "waiting", old),
    source(4, "waiting", { attention: "later" as Attention, ...old }),
    source(5, "needs_you", { attention: "asked", task: { decision: answered } }),
  ])).toEqual([]);
});

it("ends a dismissal with a new revision, reason or question, and not before", () => {
  const asked = (change: Parameters<typeof source>[2]) =>
    source(1, "needs_you", { attention: "question", evidence: "r:1", ...change });
  const [{ key }] = pick([asked({})]);
  expect(ids([asked({})], [key])).toEqual([]);
  expect(ids([asked({ task: { updatedAt: NOW - DAY } })], [key])).toEqual([]);
  expect(ids([asked({ task: { revision: 2 } })], [key])).toEqual([1]);
  expect(ids([asked({ attention: "approval" })], [key])).toEqual([1]);
  expect(ids([asked({ evidence: "r:2" })], [key])).toEqual([1]);
});

it("leaves the result of a part to the worker that split the task while it works", () => {
  const part = source(2, "waiting", { attention: "review", task: { parentTask: 1, byWorker: true } });
  expect(ids([source(1, "in_progress", { active: true }), part])).toEqual([]);
  expect(ids([source(1, "in_progress"), part])).toEqual([2]);
});
