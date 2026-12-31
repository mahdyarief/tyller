// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import type { WorkerSession } from "../WorkerPanel";
import { sessionKey, type TaskItem } from "../workerSessionModel";
import { record, reply } from "./fixtures";
import { optionCounts } from "./questionRows";

const coordinatorChat = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "connected",
}));
afterEach(cleanup);

const scope = { bootId: "boot", spaceId: "decision", activationEpoch: 4 };
const title = "Install the coordinator package";
const asks = (id: number, more = {}) => ({
  id,
  title,
  revision: 1,
  status: "needs_you",
  decision: { revision: 1, question: "Install now?", choices: ["Yes", "No"] },
  ...more,
});
const event = (seq: number, task: number, run = "", summary?: string) => ({
  ...record(seq, ""),
  turn: null,
  item: {
    kind: "worker" as const,
    run,
    task: String(task),
    summary: summary ?? `${title} · needs_you`,
  },
});

async function mount(
  first: object[],
  records: ReturnType<typeof event>[],
  waits: object[] = [],
) {
  const [tasks, update] = createSignal(first);
  const openChatTask = vi.fn();
  const session = {
    scope,
    key: sessionKey(scope),
    props: { ...scope, openChatTask },
    catalog: () => ({ tasks: tasks() }),
    runs: () => [],
  } as unknown as WorkerSession;
  coordinatorChat.mockImplementation(async () => ({
    ...reply({ page: { records, nextBefore: null } }),
    wake: { waits },
  }));
  render(() => (
    <CoordinatorChat spaceId="decision" activationEpoch={4} session={session} />
  ));
  await screen.findByLabelText("Message coordinator");
  const set = (next: object[]) => {
    update(next);
    flush();
  };
  return { set, openChatTask };
}
const cards = () => document.querySelectorAll("[data-chat-task-card]");
const work = () => screen.queryByRole("region", { name: "Space work" });

it("shows one decision once, and each usual view again after the answer", async () => {
  const { set, openChatTask } = await mount([asks(39)], [event(1, 39)]);
  const block = await screen.findByRole("group", { name: "Needs you" });
  expect(block.textContent).toBe(
    `Needs you#39 ${title}Install now?2 optionsReview decision`,
  );
  expect(cards()).toHaveLength(0);
  expect(work()).toBeNull();
  expect(screen.getAllByText("Needs you")).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Review decision" }));
  const link = screen.getByRole("button", { name: `Open task #39 ${title}` });
  expect(link.title).toBe(title);
  fireEvent.click(link);
  expect(openChatTask.mock.calls).toEqual([[39], [39]]);

  set([{ ...asks(39), status: "in_progress" }]);
  expect(screen.queryByRole("group", { name: "Needs you" })).toBeNull();
  expect(cards()).toHaveLength(1);
  expect(work()?.textContent).toBe(`#39 ${title} Open task`);
});

it("keeps other tasks with the same text, waits and unique reports", async () => {
  await mount(
    [asks(39), { ...asks(40), status: "in_progress", decision: null }],
    [
      event(1, 39),
      event(2, 40, "", `${title} · in_progress`),
      event(3, 39, "run-39", "Kai · question · Tests passed, install next?"),
    ],
    [{ task: 39, state: "waiting" }],
  );
  await screen.findByRole("group", { name: "Needs you" });
  // The report of the worker is nowhere else, so its card stays.
  expect(cards()).toHaveLength(2);
  expect(screen.getByText("Tests passed, install next?")).toBeTruthy();
  const rows = [...(work()?.querySelectorAll("li") ?? [])];
  expect(rows.map((row) => row.textContent)).toEqual([
    `#39 ${title} 1 wait · Open task`,
    `#40 ${title} Open task`,
  ]);
  expect(work()?.textContent).not.toContain("decision");
});

it.each([
  { phases: [{ name: "build", done: false }] },
  { testOutcome: "passed" },
])("keeps a card with progress or evidence: %o", async (more) => {
  await mount([asks(39, more)], [event(1, 39)]);
  await screen.findByRole("group", { name: "Needs you" });
  expect(cards()).toHaveLength(1);
});

it("counts the options that the question has and names no others", () => {
  const counts = (decision: object) =>
    optionCounts({ decision } as unknown as TaskItem);
  const choices = ["Yes", "No", "Later"];
  expect(counts({ choices, recommended: "No" })).toBe(
    "3 options · 1 recommended",
  );
  expect(counts({ choices, recommended: null })).toBe("3 options");
  expect(counts({ choices, recommended: "Gone" })).toBe("3 options");
  expect(counts({ choices: ["Yes"] })).toBe("1 option");
  expect(counts({ choices: [] })).toBeUndefined();
});

it("shows when the question was asked, and nothing when that is unknown", async () => {
  const hour = 3_600_000;
  const now = Date.now();
  const ask = {
    ...record(1, ""),
    source: "tool" as const,
    timestampMs: now - 3 * hour,
    item: {
      kind: "effectEnded" as const,
      operation: "ask_owner",
      success: true,
      receipt: JSON.stringify({ task: 39, revision: 1, question: "Install?" }),
    },
  };
  // A later change moves the task's own time, never that of the question.
  const changed = { revision: 5, updatedAt: now - hour };
  const { set } = await mount(
    [asks(39, changed), asks(40, changed), asks(41, { updatedAt: now - hour })],
    [ask as never],
  );
  await screen.findAllByRole("group", { name: "Needs you" });
  const time = (id: number) =>
    document.querySelector(`[data-owner-question="${id}"] time`);
  expect(time(39)?.textContent).toBe("3 h ago");
  expect(time(40)).toBeNull();
  expect(time(41)?.textContent).toBe("1 h ago");
  set([asks(41, { updatedAt: undefined })]);
  expect(time(41)).toBeNull();
});
