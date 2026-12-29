// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, For } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { coordinatorReply } from "../tests/fixtures/coordinator";
import type { WorkerSession } from "../WorkerPanel";
import { record } from "./fixtures";
import { rows } from "./history";
import { TrackedRequest, trackedTitle } from "./TaskTracking";
import { WorkerPermission } from "./WorkerPermission";

afterEach(cleanup);

const rights = coordinatorReply().access.rights;
const enabled = coordinatorReply({ delegation: "available", rights: { ...rights, terminalMcp: true, delegate: true } }).access;

function mount(access = enabled, epoch = 1, send = vi.fn()) {
  const session = {
    send, catalog: () => ({ tasks: [] }), props: { name: "Atlas", bootId: "boot" },
  } as unknown as WorkerSession;
  render(() => <WorkerPermission access={access} session={session} spaceId="s" epoch={epoch}
    opened={false} close={() => {}} refresh={() => {}} canRetry retry={() => {}} />);
  return { send };
}

const user = (text = "Fix the parser\nand its tests") => ({
  ...record(1, ""), timestampMs: 100, source: "desktop", request: "one",
  item: { kind: "user" as const, text, fingerprint: "" },
});
const ended = (seq: number, operation: string, receipt: string, success = true) => ({
  ...record(seq, ""), item: { kind: "effectEnded" as const, operation, receipt, success },
});
const turn = (state: "completed" | "uncertain") => ({
  ...record(9, ""), item: { kind: "turn" as const, state, reason: null },
});
type Task = { id: number; title: string; createdAt: number };

function show(records: Parameters<typeof rows>[0], initial: Task[] = [], openChatTask?: (id: number) => void) {
  const [tasks, setTasks] = createSignal(initial);
  const session = { catalog: () => ({ tasks: tasks() }), props: { openChatTask } } as unknown as WorkerSession;
  render(() => <For each={rows(records)}>{(row) => <TrackedRequest row={row} session={session} />}</For>);
  return setTasks;
}

it("says that tasks are off in a fresh Space and opens the existing consent", async () => {
  const { send } = mount(coordinatorReply().access, 0);
  expect(screen.getByLabelText("Task tracking").textContent).toContain("Tasks are off for the Coordinator.");
  fireEvent.click(screen.getByText("Turn on"));
  await screen.findByText("Allow workers");
  expect(send).not.toHaveBeenCalled();
});

it("only explains to a device that may not turn tasks on", () => {
  mount(coordinatorReply({ delegation: "askOwner", rights: { ...rights, manage: false } }).access);
  expect(screen.getByText(/Ask a Space manager to turn them on/)).toBeTruthy();
  expect(screen.queryByText("Turn on")).toBeNull();
});

it("stays silent with tools on and after a plain question", () => {
  mount();
  expect(screen.queryByRole("status")).toBeNull();
});

it("names the task the host made and opens it, with nothing to press first", () => {
  const open = vi.fn();
  show([user(), ended(2, "track_turn", '{"auto":true,"task":12}'), turn("completed")],
    [{ id: 12, title: "Fix the parser", createdAt: 200 }], open);
  expect(screen.getByLabelText("Tracked task").textContent).toBe("Tracked as#12 Fix the parser");
  // A button keeps its full width by default, and a long title then widens the whole chat.
  expect(screen.getByRole("button").classList).not.toContain("shrink-0");
  fireEvent.click(screen.getByRole("button"));
  expect(open).toHaveBeenCalledExactlyOnceWith(12);
});

it("keeps the receipt without a link when the task is gone or cannot be opened", () => {
  show([user(), ended(2, "track_turn", '{"auto":true,"task":12}'), turn("completed")], [], vi.fn());
  expect(screen.getByLabelText("Tracked task").textContent).toBe("Tracked as#12 Fix the parser");
  expect(screen.queryByRole("button")).toBeNull();
});

it("stays silent for a question and for a task the Coordinator made itself", () => {
  show([user("What is this?"), turn("completed")]);
  show([user(), ended(2, "task_create", '{"task":7}'), turn("completed")], [{ id: 7, title: "Parser", createdAt: 200 }]);
  expect(screen.queryByLabelText("Tracked task")).toBeNull();
});

it("finds the task of a turn that a restart closed, but not an older one", async () => {
  const setTasks = show([user(), turn("uncertain")], [{ id: 3, title: "Fix the parser", createdAt: 99 }]);
  expect(screen.queryByLabelText("Tracked task")).toBeNull();
  setTasks([{ id: 4, title: "Fix the parser", createdAt: 100 }]);
  await waitFor(() => expect(screen.getByLabelText("Tracked task").textContent).toContain("#4"));
});

it.each([
  ["queue_full", /task list is full/],
  ["not_granted", /device may not add tasks/],
  ["unavailable", /could not be saved/],
])("says why a request is not tracked: %s", (code, text) => {
  show([user(), ended(2, "track_turn", JSON.stringify({ untracked: code }), false), turn("completed")]);
  expect(screen.getByText(text)).toBeTruthy();
});

it("shows the task once a later try made it", () => {
  show([user(), ended(2, "track_turn", '{"untracked":"queue_full"}', false),
    ended(3, "track_turn", '{"auto":true,"task":12}'), turn("completed")]);
  expect(screen.queryByText(/Not tracked/)).toBeNull();
  expect(screen.getByLabelText("Tracked task")).toBeTruthy();
});

it("cuts a title like the host does", () => {
  expect(trackedTitle(`\u202e${"😀".repeat(300)}`)).toBe(`${"😀".repeat(79)}…`);
  expect(trackedTitle("  Fix\u202e it\nmore")).toBe("Fix it");
});
