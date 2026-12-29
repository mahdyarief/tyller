// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { coordinatorReply } from "../tests/fixtures/coordinator";
import type { WorkerSession } from "../WorkerPanel";
import { record } from "./fixtures";
import { type HistoryEntry, rows, untracked } from "./history";
import { trackedTask } from "./TaskTracking";
import { WorkerPermission } from "./WorkerPermission";

afterEach(cleanup);

const rights = coordinatorReply().access.rights;
const enabled = coordinatorReply({ delegation: "available", rights: { ...rights, terminalMcp: true, delegate: true } }).access;
const entry = (reason: string | null, user = "Fix the parser\nand its tests"): HistoryEntry => ({
  seq: 1, record: { ...record(1, ""), timestampMs: 100 }, events: [], user, state: "completed", reason,
});

function mount(access = enabled, latest = entry(null), epoch = 1, send = vi.fn()) {
  const [tasks, setTasks] = createSignal<{ id: number; title: string; createdAt: number }[]>([]);
  const session = {
    send, catalog: () => ({ tasks: tasks() }), props: { name: "Atlas", bootId: "boot" },
  } as unknown as WorkerSession;
  render(() => <WorkerPermission access={access} session={session} spaceId="s" epoch={epoch} latest={latest}
    opened={false} close={() => {}} refresh={() => {}} canRetry retry={() => {}} />);
  return { send, setTasks };
}

it("says that tasks are off in a fresh Space and opens the existing consent", async () => {
  const { send } = mount(coordinatorReply().access, entry("untracked"), 0);
  expect(screen.getByLabelText("Task tracking").textContent).toContain("Tasks are off for the Coordinator.");
  expect(screen.queryByText("Track as task")).toBeNull();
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

it("tracks the request once under its turn", async () => {
  const send = vi.fn(async () => ({ added: 12 }));
  mount(enabled, entry("untracked"), 1, send);
  const button = screen.getByText("Track as task");
  fireEvent.click(button);
  fireEvent.click(button);
  await screen.findByText(/Tracked as task #\s*12/);
  expect(send).toHaveBeenCalledOnce();
  expect(send).toHaveBeenCalledWith({
    kind: "addTask", spaceId: "s", activationEpoch: 1, bootId: "boot", requestId: "chat-t",
    title: "Fix the parser", note: "Fix the parser and its tests",
  });
});

it("finds the task again after a restart, but not an older one", async () => {
  const { setTasks } = mount(enabled, entry("untracked"));
  setTasks([{ id: 3, title: "Fix the parser", createdAt: 99 }]);
  await waitFor(() => expect(screen.getByText("Track as task")).toBeTruthy());
  setTasks([{ id: 4, title: "Fix the parser", createdAt: 100 }]);
  await screen.findByText(/Tracked as task #\s*4/);
  expect(screen.queryByText("Track as task")).toBeNull();
});

it("keeps the offer after a failure", async () => {
  mount(enabled, entry("untracked"), 1, vi.fn(async () => { throw Error("queue_full"); }));
  fireEvent.click(screen.getByText("Track as task"));
  await screen.findByRole("alert");
  expect(screen.getByText("Track as task")).toBeTruthy();
});

it("fits any request into the limits of a task", () => {
  const { title, note } = trackedTask(`\u202e${"😀".repeat(300)}`);
  expect([[...title].length, [...note].length]).toEqual([80, 240]);
  expect(trackedTask("Fix it")).toEqual({ title: "Fix it", note: "" });
});

it("offers to track an interrupted request until it has a task", async () => {
  const message = (text: string, source = "desktop", request = "one") => ({
    ...record(1, ""), source, request, item: { kind: "user" as const, text, fingerprint: "" },
  });
  const stop = { ...record(9, ""), item: { kind: "turn" as const, state: "uncertain" as const, reason: "restart" } };
  const receipt = (operation: string, text: string, success = true) => ({
    ...record(2, ""), source: "tool", item: { kind: "effectEnded" as const, operation, receipt: text, success },
  });
  const offered = (...records: Parameters<typeof rows>[0]) =>
    untracked(rows(records).find((row) => row.user !== undefined)!);
  const fix = message("Fix the parser");
  expect(offered(fix, stop)).toBe(true);
  expect(offered(fix, receipt("task_create", '{"task":7}', false), stop)).toBe(true);
  expect(offered(fix, receipt("agent_list", "{}"), receipt("shell", "text"), stop)).toBe(true);
  expect(offered(fix, receipt("task_create", '{"task":7}'), stop)).toBe(false);
  // An owner question is shown as its own row, but still names the task.
  expect(offered(fix, receipt("ask_owner", '{"task":7,"revision":2,"question":"Which?"}'), stop)).toBe(false);
  expect(offered(message("Is it green?"), stop)).toBe(false);
  expect(offered(message("Fix it", "automatic"), stop)).toBe(false);
  expect(offered(message("Fix it", "desktop", "answer/7/2"), stop)).toBe(false);

  const send = vi.fn(async () => ({ added: 12 }));
  mount(enabled, { ...entry("restart"), state: "uncertain" }, 1, send);
  fireEvent.click(screen.getByText("Track as task"));
  await screen.findByText(/Tracked as task #\s*12/);
});
