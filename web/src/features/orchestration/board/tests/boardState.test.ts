import { expect, it, vi } from "vitest";
import { addErrorText, checkDraft, createRequestIds } from "../addTaskState";
import { createBoardRequests, isDenied } from "../boardRequests";
import {
  type BoardCard,
  cardLabel,
  columnOf,
  projectBoard,
  type SpaceBoard,
  shownSpaces,
} from "../boardState";
import { boardReply, space, task } from "./fixtures";

const board = (
  at: ReturnType<typeof space>,
  tasks: ReturnType<typeof task>[],
): SpaceBoard => ({
  space: at,
  reply: boardReply(tasks),
  refresh: vi.fn(),
  adopt: vi.fn(),
});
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
  expect(rows.map((row) => [columnOf(row), cardLabel(row)])).toEqual([
    ["backlog", "Planned"],
    ["working", "Running"],
    ["working", "Waiting"],
    ["needs_you", "Needs you"],
    ["done", "Done"],
    ["done", "Canceled"],
  ]);
});

it("follows the attention of the host for every open status, never for a closed one", () => {
  const row = (status: "in_progress" | "waiting" | "done", attention: "quiet" | "review") =>
    task(1, "a", { status, attention });
  expect(columnOf(row("in_progress", "quiet"))).toBe("needs_you");
  expect(cardLabel(row("in_progress", "quiet"))).toBe("Needs check");
  expect(columnOf(row("waiting", "review"))).toBe("needs_you");
  expect(columnOf(row("done", "review"))).toBe("done");
  expect(cardLabel(row("done", "review"))).toBe("Done");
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

it("shows the chosen Space, and all when it is gone", () => {
  const all = [space("a", "Alpha"), space("b", "Beta")];
  expect(shownSpaces(all, "b")).toEqual([all[1]]);
  expect(shownSpaces(all, "gone")).toEqual(all);
  expect(shownSpaces(all)).toEqual(all);
});

it("checks a draft as the host does", () => {
  const draft = { spaceId: "a", title: " Fix\tit ", note: "one\n two " };
  expect(checkDraft(draft)).toEqual({ task: { title: "Fix it", note: "one two" } });
  expect(checkDraft({ ...draft, note: " " })).toEqual({ task: { title: "Fix it" } });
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
  for (const error of ["queue_full", { code: "forbidden", message: "queue_full" }])
    expect(addErrorText(error, "Alpha")).toMatch(/^Alpha is full\./);
  expect(isDenied({ code: "forbidden", message: "not granted" })).toBe(true);
  expect(isDenied("wrong workspace window")).toBe(true);
  expect(isDenied("unavailable")).toBe(false);
  expect(isDenied(new Error("offline"))).toBe(false);
});

it("reads at most four Spaces at once, also after one fails", async () => {
  const open: { resolve: (value: unknown) => void; reject: (error: unknown) => void }[] = [];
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
  expect(await Promise.all(reads)).toEqual(["failed", "ok", "ok", "ok", "ok", "ok"]);
});
