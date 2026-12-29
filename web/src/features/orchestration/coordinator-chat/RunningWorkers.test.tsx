// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { Run, TaskItem, WorkerSession } from "../WorkerPanel";
import { RunningWorkers } from "./RunningWorkers";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function worker(runId: string, patch: Partial<Run> = {}): Run {
  return { runId, child: true, status: "running", tabName: runId, provider: "codex",
    revision: 2, canTakeover: false, tabId: 42, ...patch };
}

function mount(initial: Run[], tasks: TaskItem[] = []) {
  const [runs, update] = createSignal(initial);
  const [confirmStop, setConfirmStop] = createSignal<ReturnType<WorkerSession["confirmStop"]>>();
  const focus = vi.fn(), openChatTask = vi.fn(), confirmStopRun = vi.fn();
  const session = { runs, catalog: () => ({ tasks }), focus, props: { openChatTask },
    busy: () => false, confirmStop, setConfirmStop, confirmStopRun } as unknown as WorkerSession;
  render(() => <RunningWorkers session={session} />);
  return { update, focus, openChatTask, confirmStopRun, confirmStop };
}
const button = (name: string | RegExp) => screen.getByRole("button", { name });
async function open(name: string) {
  const pill = button(name);
  fireEvent.click(pill);
  flush();
  await screen.findByRole("dialog", { name: "Active workers" });
  // Allow the shared popover to install its document dismissal listeners.
  await new Promise(resolve => setTimeout(resolve, 0));
  return pill;
}

it("reflects live child runs only and removes the last worker without polling", async () => {
  const { update } = mount([worker("engine", { child: false }), worker("manual", { status: "manual" }),
    worker("finished", { complete: true }), worker("idle", { free: true }), worker("bad", { status: "failed" })]);
  expect(screen.queryByRole("button")).toBeNull();
  update([worker("a", { status: "waiting_paste", pasteState: "typing" })]);
  flush();
  await open("1 worker");
  expect(screen.getByText("Starting")).toBeTruthy();
  update([worker("a", { status: "question" }), worker("b", { status: "reported", recipient: "coordinator" })]);
  flush();
  expect(button("2 workers · 1 needs you")).toBeTruthy();
  expect(screen.getByText("Waiting for Coordinator")).toBeTruthy();
  update([]);
  flush();
  expect(screen.queryByRole("button")).toBeNull();
});

it("orders requests before older work, navigates rows, and restores focus on Escape", async () => {
  const now = Date.now();
  mount([worker("a", { startedAt: now, title: "New", wait: { reason: "input", source: "prompt", observedAt: now } }),
    worker("b", { startedAt: now - 240000, title: "Old" }), worker("c", { startedAt: now })],
    [{ id: 1, runs: ["c"], title: "Review", status: "needs_you", revision: 1 }]);
  const pill = await open("3 workers · 1 needs you");
  const first = button(/Review Needs you/);
  await waitFor(() => expect(document.activeElement).toBe(first));
  fireEvent.keyDown(first, { key: "ArrowDown" });
  expect(document.activeElement).toBe(button(/Old Running · 4m/));
  fireEvent.keyDown(button(/Old/), { key: "ArrowDown" });
  expect(document.activeElement).toBe(button(/New Waiting for input/));
  fireEvent.keyDown(button(/New/), { key: "ArrowUp" });
  expect(document.activeElement).toBe(button(/Old/));
  fireEvent.keyDown(button(/Old/), { key: "Escape" });
  flush();
  await waitFor(() => expect(document.activeElement).toBe(pill));
});

it("uses the shared tab action even for view-only workers and opens Tasks for a missing tab", async () => {
  const { focus, openChatTask } = mount([worker("a"), worker("b", { tabId: undefined })],
    [{ id: 14, runs: ["b"], title: "Inspect", status: "in_progress", revision: 1 }]);
  await open("2 workers");
  expect(screen.queryByRole("button", { name: /Stop/ })).toBeNull();
  fireEvent.click(button(/Codex/i));
  flush();
  expect(focus).toHaveBeenCalledWith(42);
  await open("2 workers");
  fireEvent.click(button(/Inspect/));
  expect(openChatTask).toHaveBeenCalledWith(14);
});

it("requires confirmation for the selected worker and hides stop on permission loss", async () => {
  const { update, confirmStop, confirmStopRun, focus } = mount([worker("a", { title: "Docs", canStop: true })]);
  await open("1 worker");
  fireEvent.click(button("Stop Docs"));
  flush();
  expect(confirmStop()).toMatchObject({ runId: "a", revision: 2 });
  expect(confirmStopRun).not.toHaveBeenCalled();
  expect(focus).not.toHaveBeenCalled();
  fireEvent.click(button("Confirm stop"));
  expect(confirmStopRun).toHaveBeenCalledOnce();
  update([worker("a", { canStop: false })]);
  flush();
  expect(screen.queryByRole("button", { name: /stop/i })).toBeNull();
});

it("keeps the control in the chat column and makes room for the open list", async () => {
  let resized = () => {};
  vi.stubGlobal("ResizeObserver", class {
    constructor(changed: () => void) { resized = changed; }
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  mount([worker("a")]);
  const row = button("1 worker").parentElement;
  expect(row?.className).toContain("max-w-3xl");
  expect(row?.style.paddingTop).toBe("");
  const pill = await open("1 worker");
  const list = screen.getByRole("dialog", { name: "Active workers" });
  expect(list.dataset.placement).toBe("top-start");
  Object.defineProperty(list, "offsetHeight", { value: 44 });
  Object.defineProperty(row, "clientWidth", { value: 336 });
  resized();
  flush();
  expect(row?.style.paddingTop).toContain("44px");
  expect(screen.getByRole("group", { name: "Workers" }).style.width).toContain("336px");
  fireEvent.click(pill);
  flush();
  expect(row?.style.paddingTop).toBe("");
});
