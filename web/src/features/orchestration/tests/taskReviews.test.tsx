// @vitest-environment jsdom
import type { ChatAction } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { OpenCoordinator } from "../coordinatorTab";
import TasksPage from "../TasksPage";
import { askNote } from "../taskReviews";
import type { Run, TaskItem, WorkerResult, WorkerSession } from "../WorkerPanel";
import { coordinatorReply } from "./fixtures/coordinator";

const api = vi.hoisted(() => ({ request: vi.fn() }));
vi.mock("../coordinator-chat/chatRequest", () => ({ chatRequest: api.request }));
const [chatTopic, setChatTopic] = createSignal<{ revision: number; generation: number; asks?: number }>();
vi.mock("@/core/state", () => ({ useStateStreamToken: () => () => 1, useTopic: () => ({ get value() { return chatTopic(); } }) }));

const review = { task: 2, seq: 8, reviewing: false, paused: false, waiting: false, reason: null };
const NAME = "Review with Coordinator";
const calls = { focus: vi.fn(), openContinue: vi.fn(), openChat: vi.fn(), act: vi.fn() };
let pending: object[], asked: object[], pulls: object[], chat: object, rights: object;
beforeEach(() => {
  vi.clearAllMocks();
  pending = [review];
  asked = [];
  pulls = [];
  chat = {};
  rights = {};
  api.request
    .mockReset()
    .mockImplementation(async (_scope: unknown, action: ChatAction) => {
      if (action.kind !== "snapshot") return { kind: "changed" };
      const reply = coordinatorReply();
      return {
        ...reply,
        access: {
          ...reply.access,
          rights: { ...reply.access.rights, ...rights },
        },
        snapshot: {
          ...reply.snapshot,
          change: { ...reply.snapshot.change, activationEpoch: 1 },
          available: true,
          canAssign: true,
          readOnly: false,
          activeTurn: null,
          ...chat,
        },
        wake: { follow: { enabled: true, pending, asked }, pulls },
      };
    });
});
afterEach(cleanup);

function mount(change: Partial<TaskItem> = {}, catalog: WorkerResult = {}, live?: Run[]) {
  const [task, setTask] = createSignal<TaskItem>({ id: 2, title: "Fix the page", status: "waiting", revision: 1,
    runs: ["r"], setBy: "tyller", note: "Reported, coordinator checks it", ...change });
  const session = {
    key: "k", props: {}, scope: { spaceId: "a", activationEpoch: 1 }, busy: () => false, error: () => undefined,
    runs: () => live ?? [{ runId: "r", tabId: 7, tabName: "page", provider: "codex", status: "complete", complete: true, revision: 1, report: "Two files changed" }],
    catalog: () => ({ tasks: [task()], ...catalog }), confirmStop: () => undefined, continuing: () => undefined,
    worktreeRoot: () => undefined, focus: calls.focus, act: calls.act, openContinue: calls.openContinue,
  } as unknown as WorkerSession;
  render(() => <OpenCoordinator value={() => calls.openChat}><TasksPage session={session} /></OpenCoordinator>);
  flush();
  return setTask;
}

it("asks the Coordinator from the task card and then shows the running review", async () => {
  mount();
  const button = await screen.findByRole("button", { name: NAME });
  expect(screen.getByText("Not reviewed yet.")).toBeTruthy();
  expect(screen.queryByText("Reported, coordinator checks it")).toBeNull();
  // One main action. The report and the rest are in More.
  expect(main()).toEqual(["Review"]);
  expect(screen.queryByRole("button", { name: "View result" })).toBeNull();
  expect(screen.queryByText(/^(Done|Worker reported done)$/)).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: /^More:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "View result" }));
  expect(await screen.findByText("Two files changed")).toBeTruthy();
  pending = [{ ...review, reviewing: true }];
  fireEvent.click(button);
  expect(await screen.findByText("Coordinator reviewing…")).toBeTruthy();
  expect(api.request).toHaveBeenCalledWith(expect.anything(), { kind: "continueWorker", task: 2, seq: 8, generation: 1 });
  expect(screen.queryByRole("button", { name: NAME })).toBeNull();
});

it("says only once that a report waits for the turn limit", async () => {
  pending = [{ ...review, waiting: true, reason: "Hourly limit reached, it goes on in about 5 min" }];
  mount({ turnAt: Math.floor(Date.now() / 1000) + 300 });
  expect(await screen.findByText(/^Waits for the turn limit, goes on /)).toBeTruthy();
  await waitFor(() => expect(api.request).toHaveBeenCalled());
  expect(await screen.findByText("Reported, coordinator checks it")).toBeTruthy();
  expect(screen.queryByText(/Hourly limit/)).toBeNull();
  expect(screen.queryByRole("button", { name: NAME })).toBeNull();
});

it.each<[string, object, object, string, "ready" | "disabled" | "none"]>([
  ["the host names a reason", { reason: "Hourly limit reached" }, {}, "Not reviewed yet. Hourly limit reached.", "ready"],
  ["three tries were made", { paused: true }, {}, "Three automatic reviews left it open. Tyller asks you how to go on.", "ready"],
  ["an automatic review follows", { waiting: true }, {}, "Coordinator reviews it next.", "none"],
  ["a limit has room later", { waiting: true, reason: "Hourly limit reached, it goes on in about 5 min" }, {}, "Coordinator reviews it by itself. Hourly limit reached, it goes on in about 5 min.", "none"],
  ["another reply runs", {}, { activeTurn: "t" }, "Not reviewed yet. The Coordinator is busy with another reply.", "disabled"],
  ["this person may not assign", {}, { canAssign: false }, "Not reviewed yet.", "none"],
])("explains the card when %s", async (_, change, snapshot, note, action) => {
  pending = [{ ...review, ...change }];
  chat = snapshot;
  mount();
  expect(await screen.findByText(note)).toBeTruthy();
  const button = screen.queryByRole<HTMLButtonElement>("button", { name: NAME });
  expect(!!button).toBe(action !== "none");
  if (button) expect(button.disabled).toBe(action === "disabled");
});

it("says when the review could not start, and lets the person try again", async () => {
  mount();
  const button = await screen.findByRole("button", { name: NAME });
  api.request.mockRejectedValueOnce(new Error("turn_busy"));
  fireEvent.click(button);
  expect(await screen.findByText("Could not start the review. Try again.")).toBeTruthy();
  await waitFor(() => expect(screen.getByRole<HTMLButtonElement>("button", { name: NAME }).disabled).toBe(false));
});

it("reads nothing while no task waits, and hides the action once the task is done", async () => {
  const setTask = mount({ status: "in_progress" });
  await new Promise((done) => setTimeout(done, 20));
  expect(api.request).not.toHaveBeenCalled();
  setTask((task) => ({ ...task, status: "waiting", revision: 2 }));
  flush();
  await screen.findByRole("button", { name: NAME });
  setTask((task) => ({ ...task, status: "done", revision: 3 }));
  flush();
  expect(screen.queryByRole("button", { name: NAME })).toBeNull();
});

const gone = (state: string, more: object = {}): WorkerResult => ({ finished: [{ taskId: "r", state, ...more }] });
const worker = (change: Partial<Run>): Run[] => [{ runId: "r", tabName: "page", provider: "codex", status: "running", revision: 1, canTakeover: false, ...change }];
it.each<[string, Partial<TaskItem>, WorkerResult, Run[], string, keyof typeof calls]>([
  ["reported, with no review open", {}, {}, worker({ status: "complete", complete: true }), "Continue with a new worker", "openContinue"],
  ["needs you without a question", { status: "needs_you", note: "Check it" }, gone("done"), [], "Continue with a new worker", "openContinue"],
  ["stopped", { note: "Stopped" }, gone("stopped"), [], "Continue with a new worker", "openContinue"],
  ["ended", { note: "Ended" }, gone("ended"), [], "Continue with a new worker", "openContinue"],
  ["failed, with its tab open", { note: "Failed" }, {}, worker({ status: "failed", tabId: 7 }), "Open tab", "focus"],
  ["failed and gone", { note: "Failed" }, gone("failed"), [], "Continue with a new worker", "openContinue"],
  ["resumable after a restart", { note: "Open the worker tab" }, gone("unknown", { tabId: 9 }), [], "Open tab", "focus"],
  ["still connected", { note: "Reconnected" }, {}, worker({ tabId: 7 }), "Open tab", "focus"],
])("gives a task that is %s one clear action", async (_, task, catalog, live, name, call) => {
  pending = [];
  mount(task, { canStart: true, ...catalog }, live);
  const button = await screen.findByRole("button", { name });
  expect(screen.queryByText(/^Review (task|result)$/)).toBeNull();
  expect(screen.queryByRole("button", { name: NAME })).toBeNull();
  fireEvent.click(button);
  expect(calls[call]).toHaveBeenCalledOnce();
});

const reuse = { runId: "q", name: "question-ux", provider: "claude", model: null, role: null, placement: "shared" as const };
const NEW = "Continue with a new worker";
it("continues in the idle worker the host names, not in a new one", async () => {
  pending = [];
  mount({ note: "", reuse }, { canStart: true }, worker({ status: "complete", complete: true, model: "gpt", role: "reviewer" }));
  fireEvent.click(await screen.findByRole("button", { name: "Continue with question-ux" }));
  expect(calls.openContinue).toHaveBeenCalledExactlyOnceWith("task:2", {
    provider: "claude", model: undefined, role: undefined, title: "Fix the page", origin: "q", placement: "shared",
    task: 2, tabName: "question-ux", brief: "",
  });
  expect(screen.queryByText(/no idle worker/)).toBeNull();
  expect(screen.queryByRole("button", { name: NEW })).toBeNull();
});

it("says why it offers a new worker", async () => {
  pending = [];
  mount({}, { canStart: true }, worker({ status: "complete", complete: true }));
  fireEvent.click(await screen.findByRole("button", { name: NEW }));
  expect(screen.getByText("Reported, coordinator checks it")).toBeTruthy();
  expect(screen.getByRole("button", { name: NEW }).title).toBe(`${NEW}. With a new worker · no idle worker`);
  expect(calls.openContinue.mock.calls[0][1]).toMatchObject({ origin: "r", tabName: "page", provider: "codex" });
});

it("keeps a failed worker and a verified retry as they were", async () => {
  pending = [];
  mount({ reuse }, { canStart: true }, worker({ status: "failed", tabId: 7 }));
  await screen.findByRole("button", { name: "Open tab" });
  cleanup();
  mount({ reuse }, { canStart: true }, worker({ status: "failed", tabId: 7, canRetry: true, canStop: true }));
  fireEvent.click(await screen.findByRole("button", { name: "Retry in existing tab" }));
  expect(calls.openContinue.mock.calls[0][1]).toMatchObject({ origin: "r", retryOf: "r", tabName: "page", provider: "codex" });
  expect(screen.queryByText(/no idle worker/)).toBeNull();
});

it("keeps the card's buttons at the compact size of the app", async () => {
  mount({}, { canStart: true });
  await screen.findByRole("button", { name: NAME });
  expect(screen.getByRole("button", { name: NAME }).className).toMatch(/(^| )h-6( |$)/);
  expect(document.querySelector("[data-task-id] button[class*='min-h-11']")).toBeNull();
});

it("offers a new worker only after it knows that no review is open", async () => {
  mount({}, { canStart: true });
  expect(screen.queryByRole("button", { name: "Continue with a new worker" })).toBeNull();
  await screen.findByRole("button", { name: NAME });
  expect(screen.queryByRole("button", { name: "Continue with a new worker" })).toBeNull();
});

it("comments from More, on any open task and never on a closed one", async () => {
  const setTask = mount({ activity: 1 }, { canSetStatus: true });
  fireEvent.click(await screen.findByRole("button", { name: /^More:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Comment" }));
  const field = await screen.findByRole("textbox", { name: /^Comment on / });
  await waitFor(() => expect(document.activeElement).toBe(field));
  setTask((task) => ({ ...task, status: "done", revision: 2 }));
  flush();
  expect(screen.queryByRole("textbox", { name: /^Comment on / })).toBeNull();
});

it("drops \"not read\" once the worker has read the request, without another change", async () => {
  pending = [];
  asked = [{ task: 2, run: "r", state: "sent", sentAt: Date.now(), activeAt: Date.now() }];
  setChatTopic({ revision: 4, generation: 1 });
  mount({}, {}, worker({ tabId: 7 }));
  await screen.findByText("Follow-up sent, not read by the worker yet.");
  asked = [{ ...asked[0]!, state: "read" }];
  setChatTopic({ revision: 4, generation: 1, asks: 1 });
  flush();
  await screen.findByText("The worker read the follow-up. No answer yet.", {}, { timeout: 3000 });
  setChatTopic(undefined);
});

it("shows a request that a worker has not answered, also while its task runs", async () => {
  pending = [];
  asked = [{ task: 2, run: "r", state: "sent", sentAt: Date.now(), activeAt: Date.now() }];
  const setTask = mount({}, {}, worker({ tabId: 7 }));
  const line = "Follow-up sent, not read by the worker yet.";
  expect(await screen.findByText(line)).toBeTruthy();
  setTask((task) => ({ ...task, status: "in_progress", revision: 2 }));
  flush();
  expect(screen.getByText(line)).toBeTruthy();
});

it("calls out ten minutes without activity and nothing sooner", () => {
  const ask = { task: 2, run: "r", state: "read" as const, sentAt: 0, activeAt: 60_000, late: false };
  const read = "The worker read the follow-up. No answer yet.";
  expect(askNote(ask, undefined, 659_999)).toBe(read);
  expect(askNote(ask, undefined, 660_000)).toBe(`${read} No activity for 10 min.`);
  // It prints, or printed a moment ago.
  expect(askNote(ask, worker({})[0], 900_000)).toBe(read);
  expect(askNote(ask, worker({ quietSince: 600_000 })[0], 900_000)).toBe(read);
  expect(askNote(ask, worker({ quietSince: 200_000 })[0], 900_000)).toBe(`${read} No activity for 11 min.`);
  expect(askNote({ ...ask, state: "exited" }, undefined, 900_000)).toBe("The worker ended before it answered the follow-up.");
});

const byHand: Run = { runId: "r", tabId: 7, tabName: "page", provider: "freebuff", byHand: true, canReport: true,
  canTakeover: false, status: "running", revision: 1 };
const main = () => within(screen.getByRole("article")).getAllByRole("button")
  .filter((button) => "step" in button.dataset).map((button) => button.textContent);

it("keeps the paste as the one main action next to an older review and the links", async () => {
  const setTask = mount({}, {}, [{ ...byHand, status: "waiting_paste", brief: "Check the page" }]);
  await waitFor(() => expect(api.request).toHaveBeenCalled());
  setTask((task) => ({ ...task, status: "needs_you", reason: "brief", links: ["https://github.com/o/r/pull/5"] }));
  flush();
  expect(await screen.findByRole("button", { name: /^Pull request/ })).toBeTruthy();
  expect(screen.getByText("Waiting for paste")).toBeTruthy();
  expect(main()).toEqual(["Copy prompt"]);
  expect(screen.queryByRole("button", { name: NAME })).toBeNull();
});

it("offers one main action for a manual worker: the open review first, else its tab", async () => {
  mount({}, {}, [byHand]);
  expect(await screen.findByRole("button", { name: NAME })).toBeTruthy();
  expect(main()).toEqual(["Review"]);
  cleanup();
  pending = [];
  mount({}, {}, [byHand]);
  expect(await screen.findByText(/may not report by itself/)).toBeTruthy();
  expect(main()).toEqual(["Open tab"]);
  fireEvent.click(screen.getByRole("button", { name: /^More:/ }));
  expect(await screen.findByRole("menuitem", { name: "Mark as reported" })).toBeTruthy();
});

it("says that an open pull request holds a task, and one refresh ends it", async () => {
  pending = [];
  const link = "https://github.com/o/r/pull/12";
  pulls = [
    {
      task: 2,
      link,
      number: 12,
      state: "open",
      checks: null,
      head: "a",
      at: 1,
    },
  ];
  mount(
    { links: [link] },
    { canStart: true },
    worker({ status: "complete", complete: true }),
  );
  const refresh = await screen.findByRole("button", {
    name: "Refresh pull request #12",
  });
  expect(
    screen.getByText("Pull request #12 was open when last read."),
  ).toBeTruthy();
  expect(main()).toEqual(["Refresh"]);
  api.request.mockRejectedValueOnce(new Error("offline"));
  fireEvent.click(refresh);
  expect(await screen.findByText("GitHub could not be read. Try again.")).toBeTruthy();
  pulls = [{ ...pulls[0], state: "merged" }];
  fireEvent.click(await screen.findByRole("button", { name: "Refresh pull request #12" }));
  await screen.findByRole("button", { name: NEW });
  expect(screen.queryByText(/was open when last read/)).toBeNull();
  const reads = api.request.mock.calls.map(([, action]) => action).filter((action) => action.kind !== "snapshot");
  // Nothing closes the task for the person.
  expect(reads).toEqual([1, 2].map(() => ({ kind: "readPull", task: 2, link })));
});

it("keeps the answered question with the report, only when the card is open", async () => {
  mount({ decision: { revision: 1, question: "Which format?", choices: ["CSV"], recommended: null, confirm: false, answer: "CSV" } });
  await screen.findByRole("button", { name: NAME });
  expect(screen.queryByText(/Which format/)).toBeNull();
  fireEvent.click(screen.getByText("Fix the page"));
  expect(await screen.findByText("Which format? Your answer: CSV")).toBeTruthy();
  expect(screen.getByText("Two files changed")).toBeTruthy();
  expect(main()).toEqual(["Review"]);
});

it("shows a snoozed task quietly and ends the snooze from More", async () => {
  vi.setSystemTime(new Date(2026, 5, 10, 22, 30));
  try {
    const setTask = mount({}, { canSetStatus: true });
    const more = async (name: string) => {
      fireEvent.click(await screen.findByRole("button", { name: /^More:/ }));
      fireEvent.click(await screen.findByRole("menuitem", { name }));
    };
    await more("Snooze until tomorrow");
    const until = new Date(2026, 5, 11, 9).getTime();
    expect(calls.act).toHaveBeenCalledWith({ kind: "snoozeTask", task: 2, revision: 1, until });
    setTask((task) => ({ ...task, snoozedUntil: until }));
    flush();
    expect(screen.getByText("Snoozed")).toBeTruthy();
    expect(screen.getByText(/^Snoozed until .*11/)).toBeTruthy();
    expect(main()).toEqual([]);
    expect(screen.getByRole("article").dataset.accent).toBeUndefined();
    await more("End snooze");
    expect(calls.act).toHaveBeenLastCalledWith({ kind: "snoozeTask", task: 2, revision: 1, until: null });
  } finally {
    vi.useRealTimers();
  }
});

it("ignores a merged PR and an unlinked reading before a still open PR", async () => {
  pending = [];
  const seen = { task: 2, state: "open", checks: "passed", head: "abc", at: 1 };
  pulls = [
    { ...seen, link: "#13", number: 13, state: "merged" },
    { ...seen, link: "#11", number: 11 },
    { ...seen, link: "#12", number: 12 },
  ];
  mount({ links: ["#12", "#13"] });
  const refresh = await screen.findByRole("button", {
    name: "Refresh pull request #12",
  });
  fireEvent.click(refresh);
  fireEvent.click(refresh);
  expect(
    api.request.mock.calls.filter(([, action]) => action.kind === "readPull"),
  ).toHaveLength(1);
  expect(api.request).toHaveBeenCalledWith(expect.anything(), {
    kind: "readPull",
    task: 2,
    link: "#12",
  });
});
