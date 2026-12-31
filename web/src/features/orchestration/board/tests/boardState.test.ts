import { expect, it, vi } from "vitest";
import { addErrorText, checkDraft, createRequestIds } from "../addTaskState";
import { createBoardRequests, isDenied } from "../boardRequests";
import {
  type BoardCard,
  cardLabel,
  columnOf,
  coordinatorText,
  countTasks,
  formatElapsed,
  projectBoard,
  type Shown,
  scopeText,
} from "../boardState";
import { boardReply, space, task } from "./fixtures";

const board = (
  at: ReturnType<typeof space>,
  tasks: ReturnType<typeof task>[],
): Shown => ({ space: at, reply: boardReply(tasks) });
const titles = (cards: BoardCard[]) => cards.map((card) => card.task.title);

it("puts all six statuses in their column with their own label", () => {
  const rows = [
    task(1, "a"),
    task(2, "b", { status: "in_progress" }),
    task(3, "c", { status: "waiting" }),
    task(4, "d", { status: "needs_you", attention: "asked" }),
    task(5, "e", { status: "done" }),
    task(6, "f", { status: "canceled" }),
  ];
  expect(rows.map((row) => [columnOf(row), cardLabel(row)[0]])).toEqual([
    ["backlog", "Planned"],
    ["working", "In progress"],
    ["working", "Waiting"],
    ["needs_you", "Needs you"],
    ["done", "Done"],
    ["done", "Canceled"],
  ]);
});

it("asks the person for a decision or a failure and tells the rest beside the task", () => {
  const row = (
    status: "in_progress" | "waiting" | "done",
    attention: "quiet" | "review" | "question",
  ) => task(1, "a", { status, attention });
  expect(columnOf(row("in_progress", "quiet"))).toBe("working");
  expect(cardLabel(row("in_progress", "quiet"))[0]).toBe("Quiet");
  expect(columnOf(row("waiting", "review"))).toBe("working");
  expect(cardLabel(row("waiting", "review"))[0]).toBe("Ready for review");
  expect(columnOf(row("waiting", "question"))).toBe("needs_you");
  expect(
    columnOf(task(1, "a", { status: "waiting", attention: "failed" })),
  ).toBe("needs_you");
  for (const told of ["stopped", "exited"] as const)
    expect(columnOf(task(1, "a", { status: "waiting", attention: told }))).toBe(
      "working",
    );
  expect(columnOf(row("done", "review"))).toBe("done");
  expect(cardLabel(row("done", "review"))[0]).toBe("Done");
});

it("keeps the same task number of two Spaces apart", () => {
  const cards = projectBoard([
    board(space("a", "Alpha"), [task(1, "one")]),
    board(space("b", "Beta"), [task(1, "two")]),
  ]).backlog;
  expect(titles(cards)).toEqual(["one", "two"]);
  expect(new Set(cards.map((card) => card.key)).size).toBe(2);
});

it("sorts what waits longest first and what closed last first", () => {
  const at = (status: "needs_you" | "done", updatedAt: number) => ({
    status,
    updatedAt,
    ...(status === "needs_you" && { attention: "asked" as const }),
  });
  const columns = projectBoard([
    board(space("a", "Alpha"), [
      task(1, "late", at("needs_you", 9)),
      task(2, "old", at("done", 1)),
      task(9, "plan 9"),
      task(8, "plan 8"),
    ]),
    board(space("b", "Beta"), [
      task(1, "early", at("needs_you", 2)),
      task(2, "new", at("done", 5)),
    ]),
  ]);
  expect(titles(columns.needs_you)).toEqual(["early", "late"]);
  expect(titles(columns.done)).toEqual(["new", "old"]);
  expect(titles(columns.backlog)).toEqual(["plan 8", "plan 9"]);
});

it("gives every reason its own label and colours, and only Failed a solid one", () => {
  const reasons = [
    "quiet",
    "failed",
    "stopped",
    "exited",
    "review",
    "approval",
    "question",
  ] as const;
  const looks = reasons.map((attention) =>
    cardLabel(task(1, "a", { status: "waiting", attention })),
  );
  expect(looks.map(([label]) => label)).toEqual([
    "Quiet",
    "Failed",
    "Stopped",
    "Worker ended",
    "Ready for review",
    "Waiting for approval",
    "Question",
  ]);
  expect(new Set(looks.map(([, tone]) => tone)).size).toBe(reasons.length);
  expect(
    looks
      .filter(([, tone]) => tone.includes("text-white"))
      .map(([label]) => label),
  ).toEqual(["Failed"]);
  // A reason this version does not know still asks for the person.
  expect(
    cardLabel(
      task(1, "a", { status: "waiting", attention: "new" as never }),
    )[0],
  ).toBe("Needs you");
});

it("says Running only while a worker runs, and puts a failure in Needs you", () => {
  const run = { active: true, startedAt: 1 };
  expect(cardLabel(task(1, "a", { status: "in_progress", run }))[0]).toBe(
    "Running",
  );
  expect(
    cardLabel(
      task(1, "a", { status: "in_progress", run: { ...run, active: false } }),
    )[0],
  ).toBe("In progress");
  expect(cardLabel(task(1, "a", { status: "waiting", run }))[0]).toBe(
    "Waiting",
  );
  const rows = [
    task(1, "old question", {
      status: "waiting",
      attention: "question",
      updatedAt: 1,
    }),
    task(2, "new failure", {
      status: "waiting",
      attention: "failed",
      updatedAt: 9,
    }),
  ];
  expect(
    titles(projectBoard([board(space("a", "Alpha"), rows)]).needs_you),
  ).toEqual(["old question", "new failure"]);
});

it("puts parts under their task and counts them over all columns", () => {
  const { backlog, done } = projectBoard([
    board(space("a", "Alpha"), [
      task(1, "whole"),
      task(2, "other"),
      task(3, "part", { parentTask: 1 }),
      task(4, "part of part", { parentTask: 3 }),
      task(5, "ready part", { parentTask: 1, status: "done" }),
      task(6, "dropped part", { parentTask: 1, status: "canceled" }),
      task(7, "orphan", { parentTask: 99 }),
      task(8, "ring a", { parentTask: 9 }),
      task(9, "ring b", { parentTask: 8 }),
    ]),
    // The same number in another Space is another task.
    board(space("b", "Beta"), [
      task(1, "beta"),
      task(2, "beta part", { parentTask: 1 }),
    ]),
  ]);
  expect(backlog.map((card) => [card.task.title, card.nested])).toEqual([
    ["whole", false],
    ["part", true],
    ["part of part", true],
    ["other", false],
    ["orphan", false],
    ["beta", false],
    ["beta part", true],
    ["ring a", false],
    ["ring b", true],
  ]);
  expect(backlog[0].parts).toEqual({ done: 1, total: 2 });
  expect(done.map((card) => [card.parent, card.nested])).toEqual([
    ["whole", false],
    ["whole", false],
  ]);
  expect(backlog.find((card) => card.task.id === 7)?.parent).toBeUndefined();
});

it("words the elapsed time and the state of the Coordinator", () => {
  expect(formatElapsed(0, 247_900)).toBe("4:07");
  expect(formatElapsed(0, 7_500_000)).toBe("2 h 05 min");
  expect(formatElapsed(10, 0)).toBe("0:00");
  const text = (value: Parameters<typeof coordinatorText>[0]) =>
    coordinatorText(value, 65_000);
  expect(text({ state: "working", since: 5000, queued: 2 })).toBe(
    "working 1:00, 2 queued",
  );
  expect(text({ state: "working" })).toBe("working");
  expect(text({ state: "waiting" })).toBe("waiting for you");
  expect(text({ state: "failed" })).toBe("failed");
  expect(text({ state: "queued", queued: 3 })).toBe("3 queued");
  expect(text({ state: "idle" })).toBe("idle");
  expect(text({ state: "idle", terminal: { name: "lead" } })).toBe(
    "in terminal lead",
  );
});

it("counts a quiet worker as running and a question or a failure as needing the person", () => {
  const run = { active: true, startedAt: 1 };
  expect(
    countTasks([
      board(space("a", "Alpha"), [
        task(1, "a", { status: "in_progress", run }),
        task(2, "b", { status: "in_progress", run, attention: "quiet" }),
        task(3, "c", {
          status: "waiting",
          run: { ...run, active: false },
          attention: "failed",
        }),
        task(4, "d", { status: "in_progress", run, attention: "question" }),
      ]),
    ]),
  ).toEqual({ running: 3, needsYou: 2 });
});

it("says what is covered, without names on a paired device", () => {
  const boards: Shown[] = [
    { ...board(space("a", "Alpha"), []), readAt: 1000 },
    { space: space("b", "Beta") },
    { space: space("c", "Gamma"), problem: "failed" },
    { space: space("d", "Secret"), problem: "denied" },
  ];
  const text = scopeText(boards, ["Docs", "Old"], false);
  expect(text).toBe(
    `Covers 1 of 4 Spaces · 1 still loading · 1 not read · 1 not visible to this device · Off: Docs, Old`,
  );
  const paired = scopeText(boards, ["Docs", "Old"], true);
  expect(paired).toContain("2 off");
  expect(paired).not.toMatch(/Docs|Secret|Beta|Gamma/);
  expect(scopeText([], [], false)).toBe("Covers 0 of 0 Spaces");
});

it("checks a draft as the host does", () => {
  const draft = { spaceId: "a", title: " Fix\tit ", note: "one\n two " };
  expect(checkDraft(draft)).toEqual({
    task: { title: "Fix it", note: "one two" },
  });
  expect(checkDraft({ ...draft, note: " " })).toEqual({
    task: { title: "Fix it" },
  });
  const field = (more: Partial<typeof draft>) => {
    const checked = checkDraft({ ...draft, ...more });
    return "problem" in checked ? checked.problem.field : undefined;
  };
  expect(field({ title: "\n " })).toBe("title");
  // An emoji is one character, though two UTF-16 units.
  expect(field({ title: "😀".repeat(80) })).toBeUndefined();
  expect(field({ title: "x".repeat(81) })).toBe("title");
  expect(field({ note: "x".repeat(241) })).toBe("note");
  expect(field({ spaceId: "" })).toBe("space");
});

it("keeps a request id for a retry and takes a new one for other content", () => {
  const ids = createRequestIds();
  const first = ids.idFor("a", { title: "x" });
  expect(first).toMatch(/^[0-9a-f]{32}$/);
  expect(ids.idFor("a", { title: "x" })).toBe(first);
  expect(ids.idFor("b", { title: "x" })).not.toBe(first);
  const again = ids.idFor("a", { title: "x" });
  ids.stored();
  expect(ids.idFor("a", { title: "x" })).not.toBe(again);
});

it("words a full Space and tells a refusal from a failure", () => {
  for (const error of [
    "queue_full",
    { code: "forbidden", message: "queue_full" },
  ])
    expect(addErrorText(error, "Alpha")).toMatch(/^Alpha is full\./);
  const disk = "Could not save the task. Check the disk and try again.";
  expect(addErrorText(disk, "Alpha")).toBe(disk);
  expect(isDenied({ code: "forbidden", message: "not granted" })).toBe(true);
  expect(isDenied("wrong workspace window")).toBe(true);
  expect(isDenied("unavailable")).toBe(false);
  expect(isDenied(new Error("offline"))).toBe(false);
});

it("reads at most four Spaces at once, also after one fails", async () => {
  const open: {
    resolve: (value: unknown) => void;
    reject: (error: unknown) => void;
  }[] = [];
  const send = vi.fn(
    () => new Promise((resolve, reject) => open.push({ resolve, reject })),
  );
  const requests = createBoardRequests(send as never);
  const reads = Array.from({ length: 6 }, (_, i) =>
    requests.read(space(String(i), "S")).catch(() => "failed"),
  );
  await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(4));
  open[0].reject("unavailable");
  await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(5));
  open[1].resolve("ok");
  await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(6));
  for (const { resolve } of open) resolve("ok");
  expect(await Promise.all(reads)).toEqual([
    "failed",
    "ok",
    "ok",
    "ok",
    "ok",
    "ok",
  ]);
});
