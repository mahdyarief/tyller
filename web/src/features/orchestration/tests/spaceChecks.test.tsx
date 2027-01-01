// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { CheckProps } from "../checkActions";
import { TaskPullRequest } from "../TaskPullRequest";
import type { Checks, WaitStatus } from "../taskChecks";
import retrying from "./retrying.json?raw";

const task = {
  id: 5,
  revision: 3,
  title: "Release",
  status: "waiting",
  links: ["#12", "#13", "https://github.com/other/repo/pull/12"],
};
const wake = {
  canWait: true,
  canReadPull: true,
  pullRepo: "github.com/o/r",
  waits: [],
};
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});
it("can schedule a single local PR check with no GitHub events or idle reads", async () => {
  const request = vi.fn().mockResolvedValue({ kind: "changed" });
  render(() => (
    <TaskPullRequest
      tasks={[task]}
      seen={[]}
      reminders={[]}
      wake={wake}
      canAct
      request={request}
      refresh={vi.fn()}
    />
  ));
  fireEvent.click(screen.getByRole("button", { name: /Checks and waits/ }));
  expect(await screen.findByText(/No GitHub events/)).toBeTruthy();
  expect(request).not.toHaveBeenCalled();
  expect(
    screen.getAllByRole("button", { name: /Check pull request .* once/ }),
  ).toHaveLength(2);
  vi.spyOn(Date, "now").mockReturnValue(1800000000000);
  fireEvent.click(
    screen.getByRole("button", { name: /Check pull request #12 once/ }),
  );
  await waitFor(() =>
    expect(request).toHaveBeenCalledExactlyOnceWith({
      kind: "waitTask",
      task: 5,
      revision: 3,
      request: expect.stringMatching(/^[a-z0-9_-]{1,96}$/i),
      trigger: "pull",
      link: "#12",
      due: 1800003600,
    }),
  );
});

const watch: WaitStatus = {
  request: "hold12",
  task: 5,
  revision: 3,
  trigger: "pull",
  link: "#12",
  due: 1800003600,
  state: "waiting",
  next: 1800003600,
  at: null,
  attempts: 0,
};
const reminder = {
  task: 5,
  revision: 3,
  due: 1800100000,
  reason: "Check staffing",
  told: null,
  checkBack: false,
  byCoordinator: false,
  byOwner: true,
};
const button = (name: RegExp) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
async function panel(values: Partial<CheckProps> = {}) {
  const request = vi.fn().mockResolvedValue({ kind: "changed" }),
    refresh = vi.fn();
  const [status, set] = createSignal<Checks>(values.wake ?? wake);
  const [tasks, replaceTasks] = createSignal<CheckProps["tasks"]>(
    values.tasks ?? [task],
  );
  const [allowed, allow] = createSignal(values.canAct ?? true);
  const [scope, move] = createSignal("space-A/1");
  render(() => (
    <TaskPullRequest
      tasks={tasks()}
      space="Atlas"
      context={scope()}
      seen={values.seen ?? []}
      reminders={values.reminders ?? []}
      wake={status()}
      canAct={allowed()}
      request={request}
      refresh={refresh}
    />
  ));
  fireEvent.click(button(/Checks and waits/));
  await screen.findByText(/No GitHub events/);
  return { request, refresh, set, allow, move, replaceTasks };
}
it("distinguishes stale, failed and closed checks while retaining the last successful head and time", async () => {
  const prior = {
    task: 5,
    link: "#12",
    number: 12,
    at: 1700000000,
    state: "open",
    checks: "passed",
    head: "aaa11112222",
  } as const;
  const read = {
    task: 5,
    link: "#12",
    number: 12,
    repo: wake.pullRepo,
    lastSuccess: prior.at,
    attemptedAt: 1800000000,
    stale: true,
  };
  const ui = await panel({
    seen: [prior],
    wake: {
      ...wake,
      pullReads: [
        read,
        { ...read, link: "#13", number: 13, lastSuccess: null },
      ],
    },
  });
  expect(
    screen.getByText(/Out of date · Open, checks: passed at aaa1111/),
  ).toBeTruthy();
  expect(screen.getByText(/Read failed · no successful check/)).toBeTruthy();
  expect(screen.getByText(/Last successful read/)).toBeTruthy();
  expect(screen.getByText(/Reference only/)).toBeTruthy();
  expect(ui.request).not.toHaveBeenCalled();
  cleanup();
  await panel({ seen: [{ ...prior, state: "closed", checks: null }] });
  expect(
    screen.getByText(/Closed without merge, checks: unknown/),
  ).toBeTruthy();
});
it("keeps a human reminder while scheduling a change, cancelling a different wait and receiving passive outcomes", async () => {
  const ui = await panel({
    wake: { ...wake, waits: [watch] },
    reminders: [reminder],
  });
  expect(button(/Remind me of pull request #12/).disabled).toBe(true);
  expect(button(/Check pull request #12 once/).disabled).toBe(true);
  fireEvent.click(button(/Wait for change/));
  await waitFor(() => expect(ui.refresh).toHaveBeenCalledOnce());
  const start = ui.request.mock.calls[0][0];
  expect(start).toMatchObject({
    kind: "waitTask",
    trigger: "taskChanged",
    task: 5,
    revision: 3,
  });
  expect(start.link).toBeUndefined();
  ui.set({
    ...wake,
    waits: [watch, { ...start, state: "waiting", attempts: 0 }],
  });
  flush();
  fireEvent.click(button(/Cancel wait for Task #5 · PR #12/));
  await waitFor(() => expect(ui.refresh).toHaveBeenCalledTimes(2));
  expect(ui.request.mock.calls[1][0]).toEqual({
    kind: "cancelWait",
    task: 5,
    request: "hold12",
  });
  ui.set({
    ...wake,
    waits: [
      { ...watch, state: "cancelled", at: 1800000100 },
      { ...start, state: "event", at: 1800000200, attempts: 0 },
    ],
  });
  flush();
  expect(screen.queryByText("Active waits")).toBeNull();
  fireEvent.click(screen.getByText("Recent results (2)"));
  expect(screen.getByText(/· Cancelled/)).toBeTruthy();
  expect(screen.getByText(/· Task changed/)).toBeTruthy();
  expect(ui.request).toHaveBeenCalledTimes(2);
});
it("keeps the ID and deadline across uncertain retries and coalesces simultaneous clicks", async () => {
  const ui = await panel();
  ui.request.mockRejectedValueOnce(new Error("offline"));
  const schedule = button(/Check pull request #12 once/);
  fireEvent.click(schedule);
  fireEvent.click(schedule);
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /not confirmed/,
  );
  expect(ui.request).toHaveBeenCalledOnce();
  const start = ui.request.mock.calls[0][0];
  vi.spyOn(Date, "now").mockReturnValue((start.due - 600) * 1000);
  fireEvent.click(schedule);
  await waitFor(() => expect(ui.refresh).toHaveBeenCalledTimes(2));
  expect(ui.request.mock.calls[1][0]).toEqual(start);
});
it("only lets the same PR refresh once concurrently and drops a failed response after changing Space", async () => {
  const ui = await panel();
  let reject!: (reason: string) => void;
  ui.request.mockImplementationOnce(
    () =>
      new Promise((_, fail) => {
        reject = fail;
      }),
  );
  const refresh = button(/Refresh pull request #12/);
  fireEvent.click(refresh);
  fireEvent.click(refresh);
  expect(ui.request).toHaveBeenCalledExactlyOnceWith({
    kind: "readPull",
    task: 5,
    link: "#12",
  });
  fireEvent.click(button(/Refresh pull request #13/));
  await waitFor(() => expect(ui.refresh).toHaveBeenCalledOnce());
  ui.move("space-B/1");
  flush();
  reject("offline");
  await Promise.resolve();
  flush();
  expect(screen.queryByRole("dialog")).toBeNull();
  fireEvent.click(button(/Checks and waits/));
  await screen.findByText(/No GitHub events/);
  expect(screen.queryByRole("alert")).toBeNull();
  expect(ui.refresh).toHaveBeenCalledOnce();
});
it("revoked permissions leave visible results and no actions", async () => {
  const ui = await panel({ wake: { ...wake, waits: [watch] } });
  const old = button(/Cancel wait/);
  ui.allow(false);
  flush();
  old.click();
  flush();
  expect(screen.getByText(/View only/)).toBeTruthy();
  expect(
    screen.queryByRole("button", {
      name: /Refresh|Wait for change|Cancel wait|Check pull request|Remind me/,
    }),
  ).toBeNull();
  expect(ui.request).not.toHaveBeenCalled();
});
it("allows a manual repository check without offering a watch until the repo matches", async () => {
  const ui = await panel({ wake: { ...wake, pullRepo: null } });
  expect(
    screen.queryByRole("button", { name: /Check pull request/ }),
  ).toBeNull();
  expect(
    screen.getAllByRole("button", { name: /Refresh pull request/ }).length,
  ).toBeGreaterThan(0);
  ui.set({ ...wake, canReadPull: false });
  flush();
  fireEvent.click(button(/Checks and waits/));
  await screen.findByText(/No GitHub events/);
  expect(
    screen.queryByRole("button", { name: /Refresh pull request/ }),
  ).toBeNull();
  expect(button(/Wait for change/)).toBeTruthy();
  ui.set({ ...wake, canWait: false });
  flush();
  expect(
    screen.queryByRole("button", {
      name: /Wait for change|Check pull request/,
    }),
  ).toBeNull();
  expect(button(/Remind me of pull request #12/)).toBeTruthy();
});
it("retries are passive, cancellation failures are visible and cannot cancel the reminder", async () => {
  const ui = await panel({
    wake: {
      ...wake,
      waits: [{ ...watch, state: "retrying", attempts: 1, next: 1800003660 }],
    },
    reminders: [reminder],
  });
  expect(screen.getByText(/Read failed · retry/)).toBeTruthy();
  ui.request.mockRejectedValueOnce(new Error("stale_context"));
  fireEvent.click(button(/Cancel wait/));
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /task or access changed/,
  );
  expect(ui.request).toHaveBeenCalledExactlyOnceWith({
    kind: "cancelWait",
    task: 5,
    request: "hold12",
  });
  expect(button(/Cancel wait/)).toBeTruthy();
});
it("selects a deadline by keyboard for a task with no PR, then returns focus on Escape", async () => {
  const ui = await panel({ tasks: [{ ...task, links: [] }] });
  const duration = button(/Deadline in 1 hour/);
  fireEvent.keyDown(duration, { key: "Enter" });
  const option = await screen.findByRole(
    "option",
    { name: "15 minutes" },
    { timeout: 1200 },
  );
  fireEvent.keyDown(option, { key: "Enter" });
  flush();
  await vi.waitFor(() => expect(button(/Deadline in 15 minutes/)).toBeTruthy());
  vi.spyOn(Date, "now").mockReturnValue(1800000000000);
  fireEvent.click(button(/Wait for change/));
  await waitFor(() => expect(ui.refresh).toHaveBeenCalledOnce());
  expect(ui.request.mock.calls[0][0]).toMatchObject({
    kind: "waitTask",
    task: 5,
    trigger: "taskChanged",
    due: 1800000900,
  });
  const opener = button(/Checks and waits/);
  vi.restoreAllMocks();
  await vi.waitFor(() => expect(document.activeElement).toBe(duration));
  fireEvent.keyDown(duration, { key: "Escape" });
  flush();
  await vi.waitFor(() => expect(document.activeElement).toBe(opener));
});

it("keeps other reminders, displays distinct passive outcomes and never starts an automatic read", async () => {
  const waits: WaitStatus[] = (
    ["elapsed", "event", "checked", "failed", "cancelled"] as const
  ).map((state, index) => ({
    ...watch,
    request: `check-${index}`,
    state,
    at: 1800000400 + index,
  }));
  const ui = await panel({
    wake: { ...wake, waits },
    reminders: [{ ...reminder, told: 1800000000 }],
  });
  expect(button(/Remind me of pull request #13/).disabled).toBe(true);
  fireEvent.click(screen.getByText("Recent results (5)"));
  flush();
  for (const label of [
    "Deadline reached",
    "Task changed",
    "PR read",
    "Check failed",
    "Cancelled",
  ])
    expect(screen.getByText(new RegExp(`· ${label}`))).toBeTruthy();
  expect(ui.request).not.toHaveBeenCalled();
});
it("never reports success for an unrelated response or exposes a transport error", async () => {
  const ui = await panel();
  ui.request.mockResolvedValueOnce({ kind: "snapshot" });
  fireEvent.click(button(/Wait for change/));
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /not confirmed/,
  );
  ui.request.mockRejectedValueOnce(
    new Error("invalid_request: private details"),
  );
  fireEvent.click(button(/Wait for change/));
  await screen.findByText(/choose a new deadline/);
  expect(screen.queryByText(/private details|Wait saved/)).toBeNull();
});
it("keeps the chosen task across reordering and requires a new choice if it disappears", async () => {
  const next = { ...task, id: 6, title: "Next" };
  const [tasks, update] = createSignal([task]);
  const request = vi.fn().mockResolvedValue({ kind: "changed" });
  render(() => (
    <TaskPullRequest
      tasks={tasks()}
      seen={[]}
      reminders={[]}
      wake={wake}
      canAct
      request={request}
      refresh={vi.fn()}
    />
  ));
  fireEvent.click(button(/Checks and waits/));
  await screen.findByRole("button", { name: /Task to watch #5/ });
  update([next, task]);
  flush();
  expect(button(/Task to watch #5/)).toBeTruthy();
  update([next]);
  flush();
  expect(screen.queryByRole("button", { name: /Wait for change/ })).toBeNull();
  expect(request).not.toHaveBeenCalled();
  fireEvent.keyDown(button(/Task to watch Choose a task/), { key: "Enter" });
  const option = await screen.findByRole("option", { name: /#6 Next/ });
  fireEvent.keyDown(option, { key: "Enter" });
  flush();
  fireEvent.click(
    await screen.findByRole("button", { name: /Wait for change/ }),
  );
  await waitFor(() =>
    expect(request).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        kind: "waitTask",
        task: 6,
        trigger: "taskChanged",
      }),
    ),
  );
});

it("shows the Rust timer receipt after restart and cancels just that request", async () => {
  const { request } = await panel({
    tasks: [{ ...task, id: 1, revision: 1, links: ["#12"] }],
    wake: {
      ...wake,
      ...JSON.parse(retrying),
    },
  });
  expect(screen.getByText(/Read failed · retry/)).toBeTruthy();
  expect(screen.getByText(/Read failed · no successful check/)).toBeTruthy();
  expect(button(/Check pull request #12 once/).disabled).toBe(true);
  fireEvent.click(button(/Cancel wait for Task #1/));
  await waitFor(() =>
    expect(request).toHaveBeenCalledExactlyOnceWith({
      kind: "cancelWait",
      task: 1,
      request: "one",
    }),
  );
});

function deferred(ui: Awaited<ReturnType<typeof panel>>) {
  let resolve!: (result: unknown) => void;
  let reject!: (reason: string) => void;
  ui.request.mockImplementationOnce(
    () =>
      new Promise((yes, no) => {
        resolve = yes;
        reject = no;
      }),
  );
  return {
    fail: () => reject("stale_context"),
    succeed: () => resolve({ kind: "changed" }),
  };
}

it.each([
  ["task", { ...task, id: 6 }],
  ["revision", { ...task, revision: 4 }],
  ["link", { ...task, links: ["#13"] }],
] satisfies [string, typeof task][])(
  "discards a late Refresh failure after a change of %s",
  async (_, replacement) => {
    const ui = await panel();
    const read = deferred(ui);
    fireEvent.click(button(/Refresh pull request #12/));
    ui.replaceTasks([replacement]);
    flush();
    if (replacement.links.includes("#12"))
      expect(button(/Refresh pull request #12/).disabled).toBe(false);
    read.fail();
    await waitFor(() => expect(ui.refresh).toHaveBeenCalledOnce());
    expect(screen.queryByRole("alert")).toBeNull();
    expect(ui.request).toHaveBeenCalledExactlyOnceWith({
      kind: "readPull",
      task: 5,
      link: "#12",
    });
  },
);

it("tracks the chosen task while a change wait is pending without blocking a new choice", async () => {
  const ui = await panel();
  ui.replaceTasks([task, { ...task, id: 6, title: "Next" }]);
  flush();
  const pending = deferred(ui);
  fireEvent.click(button(/Wait for change/));
  flush();
  expect(button(/Wait for change/).disabled).toBe(true);
  fireEvent.keyDown(button(/Task to watch #5/), { key: "Enter" });
  const option = await screen.findByRole("option", { name: /#6 Next/ });
  fireEvent.keyDown(option, { key: "Enter" });
  flush();
  expect(button(/Wait for change/).disabled).toBe(false);
  pending.succeed();
  await waitFor(() => expect(ui.refresh).toHaveBeenCalledOnce());
  expect(screen.queryByText("Wait saved.")).toBeNull();
  expect(ui.request).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ task: 5, revision: 3, trigger: "taskChanged" }),
  );
});

it("scopes a pending PR wait to its revision and link", async () => {
  const ui = await panel();
  const pending = deferred(ui);
  fireEvent.click(button(/Check pull request #12 once/));
  flush();
  expect(button(/Check pull request #12 once/).disabled).toBe(true);
  expect(button(/Check pull request #13 once/).disabled).toBe(false);
  ui.replaceTasks([{ ...task, revision: 4 }]);
  flush();
  expect(button(/Check pull request #12 once/).disabled).toBe(false);
  pending.fail();
  await waitFor(() => expect(ui.refresh).toHaveBeenCalledOnce());
  expect(screen.queryByRole("alert")).toBeNull();
});

it("only confirms cancellation for the original wait and outcome", async () => {
  const ui = await panel({ wake: { ...wake, waits: [watch] } });
  const pending = deferred(ui);
  fireEvent.click(button(/Cancel wait/));
  ui.set({ ...wake, waits: [{ ...watch, request: "other" }] });
  flush();
  expect(button(/Cancel wait/).disabled).toBe(false);
  pending.succeed();
  await waitFor(() => expect(ui.refresh).toHaveBeenCalledOnce());
  expect(screen.queryByText("Wait cancelled.")).toBeNull();
  const another = deferred(ui);
  fireEvent.click(button(/Cancel wait/));
  ui.set({
    ...wake,
    waits: [{ ...watch, request: "other", state: "cancelled" }],
  });
  flush();
  another.succeed();
  expect(await screen.findByText("Wait cancelled.")).toBeTruthy();
  ui.set({
    ...wake,
    waits: [{ ...watch, request: "other", state: "checked" }],
  });
  flush();
  expect(screen.queryByText("Wait cancelled.")).toBeNull();
});
