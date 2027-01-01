// @vitest-environment jsdom
import { choose } from "@/ui/tests/choose";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BoardReply, BoardSpace } from "../boardRequests";
import type { BoardView } from "../boardState";
import TaskBoard from "../TaskBoard";
import { boardReply, space, task } from "./fixtures";

type Topic = { activationEpoch: number; revision: number };
const topics = vi.hoisted(() => ({
  read: (_name: string): unknown => undefined,
  held: new Map<string, number>(),
  token: (): string | undefined => "one",
}));
vi.mock("@/core/state", async () => {
  const { onCleanup } = await import("solid-js");
  return {
    useStateStreamToken: () => () => topics.token(),
    useTopic: (name: string) => {
      const count = (by: number) =>
        topics.held.set(name, (topics.held.get(name) ?? 0) + by);
      count(1);
      onCleanup(() => count(-1));
      return {
        get value() {
          return topics.read(name);
        },
      };
    },
  };
});

const alpha = space("a", "Alpha");
const beta = space("b", "Beta");
let publish: (id: string, topic?: Topic) => void;
let connect: (token: string | undefined) => void;
let replies: Record<string, () => Promise<BoardReply> | BoardReply>;
const add = vi.fn();
const older = vi.fn();
const reads = vi.fn();

beforeEach(() => {
  vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  const [store, setStore] = createSignal<Record<string, Topic | undefined>>({});
  topics.read = (name) => store()[name];
  topics.held.clear();
  const [token, setToken] = createSignal<string | undefined>("one");
  topics.token = token;
  connect = (next) => {
    setToken(next);
    flush();
  };
  publish = (id, topic) => {
    setStore((previous) => ({ ...previous, [`workers:${id}`]: topic }));
    flush();
  };
  reads.mockReset();
  add.mockReset();
  older.mockReset();
  replies = {
    a: () =>
      boardReply([
        task(1, "Alpha plan"),
        task(2, "Ask me", {
          status: "needs_you",
          attention: "question",
          note: "Keep the column?",
        }),
      ]),
    b: () => boardReply([task(1, "Beta plan")]),
  };
});
afterEach(() => {
  vi.useRealTimers();
  cleanup();
  vi.restoreAllMocks();
  // A closed dialog leaves an inert copy for its exit animation.
  document.body.replaceChildren();
});

function open(
  more: {
    spaces?: BoardSpace[];
    spaceId?: string;
    view?: BoardView;
    off?: string[];
    paired?: boolean;
  } = {},
) {
  const [spaces, setSpaces] = createSignal(more.spaces ?? [alpha, beta]);
  const [currentKey, setCurrentKey] = createSignal(alpha.key);
  const calls = {
    switchSpace: vi.fn(),
    openTask: vi.fn(),
    close: vi.fn(),
    showWindow: vi.fn(async (_id: string): Promise<unknown> => null),
  };
  const send = async (request: { kind: string; spaceId: string }) => {
    if (request.kind === "addTask") return add(request);
    if (request.kind === "closedTasks") return older(request);
    // The subscription is there before the read.
    expect(topics.held.get(`workers:${request.spaceId}`)).toBe(1);
    reads(request.spaceId);
    return replies[request.spaceId]();
  };
  const view = render(() => (
    <TaskBoard
      spaces={spaces()}
      spaceId={more.spaceId}
      currentKey={currentKey()}
      off={more.off ?? []}
      paired={more.paired ?? false}
      view={more.view ?? {}}
      send={send as never}
      {...calls}
    />
  ));
  return { ...calls, ...view, setSpaces, setCurrentKey };
}
const column = (name: string) => within(screen.getByRole("region", { name }));
const card = (name: string) => screen.findByRole("button", { name });

const tile = (name: RegExp) =>
  within(screen.getByRole("group", { name: "Spaces" })).getByRole("button", {
    name,
  });
async function filters() {
  if (screen.queryByRole("group", { name: "Spaces" })) return;
  const trigger = await screen.findByRole("button", {
    name: /^Filter by Space/,
  });
  if (trigger.getAttribute("aria-expanded") !== "true")
    fireEvent.click(trigger);
  await screen.findByRole("group", { name: "Spaces" });
  return trigger;
}
const press = async (name: RegExp) => {
  await filters();
  fireEvent.click(tile(name));
  flush();
};

it("starts with the given Space and filters without another read", async () => {
  open({ spaceId: "a" });
  await card("Alpha plan");
  expect(column("Backlog").queryByText("Alpha")).toBeNull();
  await filters();
  await vi.waitFor(() => tile(/^Beta/));
  expect(reads.mock.calls).toEqual([["a"], ["b"]]);
  expect(tile(/^Alpha/).getAttribute("aria-pressed")).toBe("true");
  expect(screen.queryByText("Beta plan")).toBeNull();
  await press(/^All Spaces/);
  expect(column("Backlog").getAllByRole("listitem")).toHaveLength(2);
  expect(column("Backlog").getByText("Alpha")).toBeTruthy();
  expect(column("Backlog").getByText("Beta")).toBeTruthy();
  await press(/^Beta/);
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "Filter by Space: Beta" }),
    ),
  );
  expect(screen.queryByText("Alpha plan")).toBeNull();
  expect(reads).toHaveBeenCalledTimes(2);
});

it("drops a revoked Space at once, also with a reply on its way", async () => {
  let answer!: (reply: BoardReply) => void;
  replies.b = () =>
    new Promise((resolve) => {
      answer = resolve;
    });
  const { setSpaces } = open();
  await card("Alpha plan");
  await vi.waitFor(() => expect(reads).toHaveBeenCalledWith("b"));
  setSpaces([alpha]);
  flush();
  answer(boardReply([task(1, "Beta plan")]));
  await new Promise((resolve) => setTimeout(resolve));
  expect(screen.queryByText("Beta plan")).toBeNull();
  expect(topics.held.get("workers:b")).toBe(0);
  setSpaces([beta]);
  flush();
  expect(screen.queryByText("Alpha plan")).toBeNull();
});

it("reads a changed Space once for a burst, and again after a missed event", async () => {
  open();
  await card("Beta plan");
  reads.mockClear();
  replies.a = () => boardReply([task(1, "Alpha later", { status: "done" })]);
  for (const revision of [1, 2, 3])
    publish("a", { activationEpoch: 1, revision });
  await card("Alpha later");
  expect(reads.mock.calls).toEqual([["a"]]);
  // Revisions 4 to 8 were lost; the reconnected stream only says 9.
  replies.a = () => boardReply([task(1, "Alpha last", { status: "canceled" })]);
  publish("a", { activationEpoch: 1, revision: 9 });
  await card("Alpha last");
  expect(column("Done").getByText("Canceled")).toBeTruthy();
  // Another activation is not this board's.
  publish("a", { activationEpoch: 2, revision: 10 });
  await new Promise((resolve) => setTimeout(resolve, 200));
  expect(reads).toHaveBeenCalledTimes(2);
});

it("releases every subscription on close", async () => {
  const { unmount } = open();
  await card("Alpha plan");
  unmount();
  expect([...topics.held.values()]).toEqual([0, 0]);
});

it("tells loading, empty, denied and failed apart, and retries", async () => {
  replies.a = () => Promise.reject("unavailable");
  open({ spaces: [alpha] });
  expect((await screen.findByRole("status")).textContent).toContain(
    "Loading tasks",
  );
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Alpha could not be read",
  );
  expect(screen.queryByText("No tasks yet.")).toBeNull();
  replies.a = () => boardReply([]);
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  await screen.findByText("No tasks yet.");
  expect(screen.queryByRole("alert")).toBeNull();
  replies.a = () =>
    Promise.reject({ code: "forbidden", message: "not granted" });
  publish("a", { activationEpoch: 1, revision: 5 });
  await screen.findByText(/may not see these tasks/);
  expect(screen.queryByRole("button", { name: "Add task" })).toBeNull();
});

it("switches columns on a phone with the arrow keys and counts each", async () => {
  open();
  await card("Ask me");
  const radio = (name: string) => screen.getByRole("radio", { name });
  expect(radio("Needs you 1").getAttribute("aria-checked")).toBe("true");
  const hidden = () =>
    [...document.querySelectorAll("[data-column]")]
      .filter((item) => item.classList.contains("max-md:hidden"))
      .map((item) => item.getAttribute("data-column"));
  expect(hidden()).toEqual(["backlog", "working", "done"]);
  radio("Needs you 1").focus();
  fireEvent.keyDown(radio("Needs you 1"), { key: "ArrowLeft" });
  fireEvent.keyDown(radio("Working 0"), { key: "ArrowLeft" });
  flush();
  expect(document.activeElement).toBe(radio("Backlog 2"));
  expect(hidden()).toEqual(["working", "needs_you", "done"]);
});

it("opens a card in its own Space once that is on screen", async () => {
  const { switchSpace, openTask, close, setCurrentKey } = open();
  const beta1 = await card("Beta plan");
  beta1.focus();
  expect(document.activeElement).toBe(beta1);
  fireEvent.click(beta1);
  flush();
  expect(switchSpace).toHaveBeenCalledWith("b");
  expect(openTask).not.toHaveBeenCalled();
  setCurrentKey(beta.key);
  flush();
  await vi.waitFor(() => expect(openTask).toHaveBeenCalledWith(1, beta.key));
  expect(close).toHaveBeenCalledTimes(1);
});

it("opens a card of the shown Space without a switch", async () => {
  const { switchSpace, openTask } = open();
  fireEvent.click(await card("Ask me"));
  flush();
  await vi.waitFor(() => expect(openTask).toHaveBeenCalledWith(2, alpha.key));
  expect(switchSpace).not.toHaveBeenCalled();
});

it("shows just the current phase on a card and none on a task without phases", async () => {
  const phases = [
    { name: "execute" as const, done: true, now: false },
    { name: "test" as const, done: false, now: true },
  ];
  replies.a = () =>
    boardReply([
      task(1, "Fix it", {
        status: "in_progress",
        phases,
        turnAt: Math.floor(Date.now() / 1000),
      }),
      task(2, "Old work"),
    ]);
  open();
  const marked = (await card("Fix it")).closest("li");
  if (!marked) throw new Error("Missing card");
  expect(
    within(marked)
      .getByText("Test")
      .closest("li")
      ?.getAttribute("aria-current"),
  ).toBe("step");
  expect(marked.textContent).not.toContain("Execute");
  expect(
    within(marked).getByText(/^Waits for the turn limit, goes on today /),
  ).toBeTruthy();
  expect(
    (await card("Old work"))
      .closest("li")
      ?.querySelector('[aria-current="step"]'),
  ).toBeNull();
});

async function openForm() {
  fireEvent.click(await screen.findByRole("button", { name: "Add task" }));
  flush();
  return within(
    screen.getByRole("form", { name: "Add a task to the backlog" }),
  );
}
const type = (field: HTMLElement, value: string) => {
  fireEvent.input(field, { target: { value } });
  flush();
};

it("asks for a title and, in all Spaces, for a Space", async () => {
  open();
  await card("Beta plan");
  const form = await openForm();
  const title = form.getByLabelText("Title");
  expect(document.activeElement).toBe(title);
  const submit = () => {
    fireEvent.submit(screen.getByRole("form"));
    flush();
  };
  submit();
  expect(form.getByRole("alert").textContent).toBe("Give the task a title.");
  expect(title.getAttribute("aria-invalid")).toBe("true");
  type(title, "Export");
  submit();
  expect(form.getByRole("alert").textContent).toBe(
    "Choose a Space for the task.",
  );
  expect(add).not.toHaveBeenCalled();
  add.mockResolvedValue({
    ...boardReply([task(1, "Beta plan"), task(2, "Export")]),
    added: 2,
  });
  await choose(form.getByRole("button", { name: /^Space/ }), "Beta");
  submit();
  await card("Export");
  expect(add.mock.calls[0][0]).toMatchObject({
    kind: "addTask",
    spaceId: "b",
    title: "Export",
  });
  expect(add.mock.calls[0][0]).not.toHaveProperty("note");
});

it("sends one task for a double submit and the same id for a retry", async () => {
  open({ spaceId: "a" });
  const form = await openForm();
  let fail!: (error: unknown) => void;
  add.mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        fail = reject;
      }),
  );
  type(form.getByLabelText("Title"), "Export");
  type(form.getByLabelText("Note"), "As CSV");
  fireEvent.submit(screen.getByRole("form"));
  fireEvent.submit(screen.getByRole("form"));
  flush();
  expect(add).toHaveBeenCalledTimes(1);
  expect(form.getByLabelText("Title")).toHaveProperty("disabled", true);
  expect(form.getByRole("button", { name: "Adding…" })).toHaveProperty(
    "disabled",
    true,
  );
  fail(new Error("offline"));
  await form.findByRole("alert");
  // The text is kept.
  expect(form.getByLabelText("Title")).toHaveProperty("value", "Export");
  add.mockResolvedValueOnce({ ...boardReply([task(3, "Export")]), added: 3 });
  fireEvent.submit(screen.getByRole("form"));
  await form.findByText("Added to the backlog of Alpha.");
  expect(add.mock.calls[1][0].requestId).toBe(add.mock.calls[0][0].requestId);
  expect(form.getByLabelText("Title")).toHaveProperty("value", "");
});

it("says when the Space is full", async () => {
  open({ spaceId: "a" });
  const form = await openForm();
  add.mockRejectedValue("queue_full");
  type(form.getByLabelText("Title"), "Export");
  fireEvent.submit(screen.getByRole("form"));
  expect((await form.findByRole("alert")).textContent).toMatch(
    /^Alpha is full\./,
  );
});

it("offers no form without permission, and Escape closes the form before the board", async () => {
  replies.a = () => boardReply([task(1, "Alpha plan")], { canAdd: false });
  const first = open({ spaceId: "a" });
  await card("Alpha plan");
  expect(screen.queryByRole("button", { name: "Add task" })).toBeNull();
  first.unmount();
  const { close } = open({ spaceId: "b" });
  await openForm();
  fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
  flush();
  expect(screen.queryByRole("form")).toBeNull();
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "Add task" }),
    ),
  );
  expect(close).not.toHaveBeenCalled();
  fireEvent.keyDown(document.body, { key: "Escape" });
  flush();
  expect(close).toHaveBeenCalled();
});

it("names the agent and its provider only on a card with a run", async () => {
  replies.a = () =>
    boardReply([
      task(1, "Alpha plan"),
      task(2, "Build it", {
        status: "in_progress",
        agent: {
          name: "worker-1",
          provider: "claude",
          model: "opus",
          role: "builder",
          coordinator: true,
        },
      }),
      task(3, "Check it", {
        status: "done",
        agent: { name: "worker-2", provider: "codex" },
      }),
    ]);
  open({ spaceId: "a" });
  const running = await card("Build it");
  const line = column("Working").getByText(/^worker-1 · claude/i);
  // All of it is text: nothing waits for a pointer.
  expect(line.textContent).toMatch(/opus · builder · for the Coordinator$/);
  expect(line.parentElement?.querySelector("svg, img")).toBeTruthy();
  expect(
    document
      .getElementById(running.getAttribute("aria-describedby") ?? "")
      ?.contains(line),
  ).toBe(true);
  expect(column("Done").getByText(/^worker-2 · codex/i)).toBeTruthy();
  expect(column("Backlog").getByRole("listitem").textContent).not.toContain(
    "·",
  );
});

const running = (startedAt: number, more = {}) => ({
  status: "in_progress" as const,
  run: { active: true, startedAt, ...more },
});

it("counts active runs independently of Working and keeps focus when a run ends", async () => {
  const start = Date.now() - 60000;
  const build = (active: boolean) =>
    task(1, "Build", {
      status: "in_progress",
      revision: active ? 1 : 2,
      run: {
        active,
        startedAt: start,
        endedAt: active ? undefined : Date.now(),
      },
      phases: [{ name: "execute", done: false, now: true }],
    });
  replies.a = () => boardReply([build(true)]);
  open({ spaces: [alpha] });
  const title = await card("Build");
  expect(screen.getByText("1 active run")).toBeTruthy();
  title.focus();
  replies.a = () => boardReply([build(false)]);
  publish("a", { activationEpoch: 1, revision: 2 });
  await screen.findByText("0 active runs");
  expect(document.activeElement).toBe(title);
  expect(column("Working").getByText("Execute")).toBeTruthy();
  expect(column("Working").queryByText("In progress")).toBeNull();
});

it("shows per Space what runs, what needs the person and the Coordinator", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const start = Date.now();
  replies.a = () =>
    boardReply(
      [
        task(
          1,
          "Build",
          running(start - 61_000, {
            progress: "Half way",
            reportedAt: start - 180_000,
          }),
        ),
        task(2, "Ask me", { status: "needs_you", attention: "question" }),
      ],
      { coordinator: { state: "working", since: start - 5000 } },
    );
  replies.b = () => boardReply([], { coordinator: { state: "waiting" } });
  open({ off: ["Docs"] });
  await card("Build");
  await filters();
  await vi.waitFor(() => tile(/^Beta/));
  expect(tile(/^Alpha/).textContent).toMatch(
    /1 running · 1 needs you.*Coordinator working 0:0\d/,
  );
  // A Coordinator shows also with no task at all.
  expect(tile(/^Beta/).textContent).toMatch(
    /0 running · 0 need you.*waiting for you/,
  );
  expect(
    tile(/^Beta/).querySelector("[data-state]")?.getAttribute("data-state"),
  ).toBe("waiting");
  await press(/^All Spaces/);
  expect(screen.getByText("Covers 2 of 2 Spaces · Off: Docs")).toBeTruthy();
  expect(column("Working").getByText(/Half way/).textContent).toMatch(
    /Half way [23] min ago/,
  );
  const before = column("Working").getByText(/^for 1:0/).textContent;
  await vi.advanceTimersByTimeAsync(3000);
  flush();
  expect(column("Working").getByText(/^for 1:0/).textContent).not.toBe(before);
});

it("uses one timer for all cards and stops it on close", async () => {
  const set = vi.spyOn(globalThis, "setInterval");
  const clear = vi.spyOn(globalThis, "clearInterval");
  replies.a = () =>
    boardReply(
      Array.from({ length: 30 }, (_, i) => task(i + 1, `Run ${i}`, running(1))),
    );
  const { unmount } = open();
  await card("Run 29");
  const clocks = set.mock.calls.flatMap(([, ms], i) =>
    ms === 1000 ? [set.mock.results[i].value] : [],
  );
  expect(clocks).toHaveLength(1);
  unmount();
  expect(clear.mock.calls.flat()).toContain(clocks[0]);
  set.mockRestore();
  clear.mockRestore();
});

it("never names a Space that a paired device may not see", async () => {
  replies.b = () =>
    Promise.reject({ code: "forbidden", message: "not granted" });
  open({ paired: true, off: ["Docs"] });
  await card("Alpha plan");
  await screen.findByText(
    /^Covers 1 of 2 Spaces · 1 not visible to this device · 1 off/,
  );
  expect(document.body.textContent).not.toMatch(/Beta|Docs/);
});

it("does not name an unread Space on a paired device when its read fails", async () => {
  replies.b = () => Promise.reject(new Error("offline"));
  open({ paired: true });
  expect((await screen.findByRole("alert")).textContent).toContain(
    "The tasks of a Space could not be read.",
  );
  expect(document.body.textContent).not.toContain("Beta");
});

it("follows a rename everywhere without another read", async () => {
  const { setSpaces } = open();
  await card("Beta plan");
  setSpaces([alpha, { ...beta, name: "Gamma" }]);
  flush();
  await filters();
  expect(tile(/^Gamma/)).toBeTruthy();
  await press(/^All Spaces/);
  expect(column("Backlog").getByText("Gamma")).toBeTruthy();
  expect(document.body.textContent).not.toMatch(/Beta(?! plan)/);
  expect(reads).toHaveBeenCalledTimes(2);
});

it("opens the right one of two tasks with the same number while Spaces switch fast", async () => {
  const { switchSpace, openTask, close, setCurrentKey } = open();
  fireEvent.click(await card("Beta plan"));
  flush();
  // Beta comes on screen, and Alpha replaces it before the task can open.
  setCurrentKey(beta.key);
  flush();
  setCurrentKey(alpha.key);
  flush();
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(openTask).not.toHaveBeenCalled();
  // The person presses the other task #1 instead; only that one opens.
  fireEvent.click(await card("Alpha plan"));
  flush();
  await vi.waitFor(() => expect(openTask).toHaveBeenCalled());
  setCurrentKey(beta.key);
  flush();
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(openTask.mock.calls).toEqual([[1, alpha.key]]);
  expect(switchSpace.mock.calls).toEqual([["b"]]);
  expect(close).toHaveBeenCalledTimes(1);
});

it("opens nothing after the board closed or the filter changed", async () => {
  const first = open();
  fireEvent.click(await card("Ask me"));
  flush();
  first.unmount();
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(first.openTask).not.toHaveBeenCalled();
  document.body.replaceChildren();
  const second = open();
  fireEvent.click(await card("Beta plan"));
  flush();
  await press(/^Alpha/);
  second.setCurrentKey(beta.key);
  flush();
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(second.openTask).not.toHaveBeenCalled();
});

it("does not open a task that is gone when its Space arrives", async () => {
  const { openTask, setCurrentKey } = open();
  fireEvent.click(await card("Beta plan"));
  replies.b = () => boardReply([task(2, "Another")]);
  publish("b", { activationEpoch: 1, revision: 4 });
  await card("Another");
  setCurrentKey(beta.key);
  flush();
  expect((await screen.findByText(/did not open/)).getAttribute("role")).toBe(
    "alert",
  );
  expect(openTask).not.toHaveBeenCalled();
});

it("comes back to the same filter, column and place after a card", async () => {
  const view: BoardView = {};
  const first = open({ view });
  await card("Alpha plan");

  await press(/^Alpha/);
  fireEvent.click(screen.getByRole("radio", { name: "Backlog 1" }));
  flush();
  const list = () =>
    document.querySelector(
      '[data-column="backlog"] [data-slot="scroll-area-viewport"]',
    ) as HTMLElement;
  list().scrollTop = 120;
  fireEvent.scroll(list());
  fireEvent.click(await card("Alpha plan"));
  flush();
  await vi.waitFor(() => expect(first.close).toHaveBeenCalled());
  first.unmount();
  document.body.replaceChildren();
  // Also from the Board button of another Space's Tasks.
  const second = open({ view, spaceId: "b" });
  await card("Alpha plan");
  expect(screen.queryByText("Beta plan")).toBeNull();
  expect(
    screen
      .getByRole("radio", { name: "Backlog 1" })
      .getAttribute("aria-checked"),
  ).toBe("true");
  await vi.waitFor(() => expect(list().scrollTop).toBe(120));
  second.unmount();
  document.body.replaceChildren();
  // Closed without a card, that button means its own Space again.
  open({ view, spaceId: "b" });
  await card("Beta plan");
  expect(screen.queryByText("Alpha plan")).toBeNull();
});

it("keeps the draft on its Space when that one goes, and asks again", async () => {
  const { setSpaces } = open({ spaceId: "b" });
  await card("Beta plan");
  const form = await openForm();
  type(form.getByLabelText("Title"), "Export");
  setSpaces([alpha]);
  flush();
  fireEvent.submit(screen.getByRole("form"));
  flush();
  expect(form.getByRole("alert").textContent).toBe(
    "Choose a Space for the task.",
  );
  expect(add).not.toHaveBeenCalled();
  expect(form.getByLabelText("Title")).toHaveProperty("value", "Export");
});

it("keeps the draft on its Space when the filter changes", async () => {
  open({ spaceId: "a" });
  await card("Alpha plan");
  const form = await openForm();
  type(form.getByLabelText("Title"), "Export");
  await press(/^Beta/);
  add.mockResolvedValue({ ...boardReply([task(3, "Export")]), added: 3 });
  fireEvent.submit(screen.getByRole("form"));
  await form.findByText("Added to the backlog of Alpha.");
  expect(add.mock.calls[0][0].spaceId).toBe("a");
});

it("ignores an add reply that is older than the rows on screen", async () => {
  open({ spaceId: "a" });
  await card("Alpha plan");
  const form = await openForm();
  const old = {
    ...boardReply([task(1, "Alpha plan"), task(3, "Export")]),
    added: 3,
  };
  let answer!: (reply: unknown) => void;
  add.mockImplementation(
    () =>
      new Promise((resolve) => {
        answer = resolve;
      }),
  );
  type(form.getByLabelText("Title"), "Export");
  fireEvent.submit(screen.getByRole("form"));
  flush();
  replies.a = () =>
    boardReply([task(1, "Alpha plan"), task(3, "Export, renamed")]);
  publish("a", { activationEpoch: 1, revision: 2 });
  await card("Export, renamed");
  answer(old);
  await form.findByText("Added to the backlog of Alpha.");
  expect(screen.queryByRole("button", { name: "Export" })).toBeNull();
  expect(screen.getByRole("button", { name: "Export, renamed" })).toBeTruthy();
});

it("reads again on a new connection at the same revision", async () => {
  open();
  await card("Beta plan");
  publish("a", { activationEpoch: 1, revision: 5 });
  await vi.waitFor(() => expect(reads).toHaveBeenCalledTimes(3));
  reads.mockClear();
  replies.a = () => boardReply([task(1, "Alpha later")]);
  connect(undefined);
  expect(reads).not.toHaveBeenCalled();
  connect("two");
  await card("Alpha later");
  expect(reads.mock.calls.flat().sort()).toEqual(["a", "b"]);
});

it("tries a failed read again by itself, keeping the rows meanwhile", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  open({ spaces: [alpha] });
  await card("Alpha plan");
  replies.a = () => Promise.reject(new Error("offline"));
  publish("a", { activationEpoch: 1, revision: 5 });
  await vi.advanceTimersByTimeAsync(200);
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Alpha may be out of date",
  );
  expect(screen.getByRole("button", { name: "Alpha plan" })).toBeTruthy();
  replies.a = () => boardReply([task(1, "Alpha later")]);
  await vi.advanceTimersByTimeAsync(5100);
  await card("Alpha later");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("drops the rows of a Space whose topic goes, also from a read under way", async () => {
  open();
  await card("Beta plan");
  publish("b", { activationEpoch: 1, revision: 1 });
  await vi.waitFor(() => expect(reads).toHaveBeenCalledTimes(3));
  let answer!: (reply: BoardReply) => void;
  replies.b = () =>
    new Promise((resolve) => {
      answer = resolve;
    });
  publish("b", { activationEpoch: 1, revision: 2 });
  await vi.waitFor(() => expect(reads).toHaveBeenCalledTimes(4));
  replies.b = () =>
    Promise.reject({
      code: "forbidden",
      message: "View permission is missing: b",
    });
  publish("b", undefined);
  expect(screen.queryByText("Beta plan")).toBeNull();
  answer(boardReply([task(1, "Beta plan")]));
  await screen.findByText(/1 not visible to this device/);
  expect(screen.queryByText("Beta plan")).toBeNull();
  expect(screen.getByRole("button", { name: "Alpha plan" })).toBeTruthy();
});

it("says that changes are not saved until they are", async () => {
  replies.a = () => boardReply([task(1, "Alpha plan")], { unsaved: true });
  open();
  expect((await screen.findByRole("alert")).textContent).toContain(
    "The last changes in Alpha are not saved yet.",
  );
  replies.a = () => boardReply([task(1, "Alpha plan")]);
  publish("a", { activationEpoch: 1, revision: 2 });
  await vi.waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
});

it("marks a Space of another window and opens that window instead of the task", async () => {
  const other = { ...beta, window: "space-b" };
  replies.b = () =>
    boardReply([task(1, "Beta plan")], { canAdd: false, window: "space-b" });
  const { showWindow, switchSpace, openTask, setSpaces } = open({
    spaces: [alpha, other],
  });
  fireEvent.click(await card("Beta plan"));
  await screen.findByText(/^The window of Beta is in front/);
  expect(column("Backlog").getByText("other window")).toBeTruthy();
  await filters();
  expect(tile(/^Beta/).textContent).toContain("other window");
  await press(/^All Spaces/);
  expect(showWindow).toHaveBeenCalledWith("b");
  showWindow.mockRejectedValue("not open");
  fireEvent.click(await card("Beta plan"));
  await screen.findByText(/^Beta is shown in another window/);
  // The main window cannot be brought to the front from here.
  setSpaces([alpha, { ...beta, window: "main" }]);
  flush();
  showWindow.mockClear();
  fireEvent.click(await card("Beta plan"));
  await screen.findByText(/^Beta is shown in another window/);
  expect(showWindow).not.toHaveBeenCalled();
  expect(switchSpace).not.toHaveBeenCalled();
  expect(openTask).not.toHaveBeenCalled();
});

it("shows Working first on a phone while nothing needs the person", async () => {
  replies.a = () => boardReply([task(1, "Build", running(1))]);
  open();
  await card("Build");
  const radio = (name: string) => screen.getByRole("radio", { name });
  expect(radio("Working 1").getAttribute("aria-checked")).toBe("true");
  expect(
    document
      .querySelector('[data-column="working"]')
      ?.classList.contains("max-md:hidden"),
  ).toBe(false);
  replies.b = () =>
    boardReply([task(1, "Ask", { status: "waiting", attention: "question" })]);
  publish("b", { activationEpoch: 1, revision: 2 });
  await vi.waitFor(() =>
    expect(radio("Needs you 1").getAttribute("aria-checked")).toBe("false"),
  );
  expect(radio("Working 1").getAttribute("aria-checked")).toBe("true");
  fireEvent.click(radio("Backlog 0"));
  flush();
  publish("b", { activationEpoch: 1, revision: 3 });
  await new Promise((resolve) => setTimeout(resolve, 200));
  expect(radio("Backlog 0").getAttribute("aria-checked")).toBe("true");
});

it("reads older closed tasks of the shown Spaces and opens one of them", async () => {
  const done = (id: number, title: string) =>
    task(id, title, { status: "done", updatedAt: id });
  replies.a = () => boardReply([done(9, "Newest")], { closedMore: true });
  older.mockRejectedValueOnce({ code: "forbidden", message: "unavailable" });
  older.mockResolvedValueOnce({
    closed: [done(7, "Older"), done(9, "Stale copy")],
    closedNext: 5,
  });
  older.mockResolvedValueOnce({ closed: [done(2, "Oldest")] });
  const { openTask, close } = open();
  await card("Newest");
  const more = () => column("Done").getByRole("button", { name: "Show more" });
  expect(screen.getByRole("heading", { name: /^Done/ }).textContent).toContain(
    "1+",
  );

  fireEvent.click(more());
  fireEvent.click(
    await column("Done").findByRole("button", { name: "Try again" }),
  );
  await card("Older");
  expect(screen.queryByText("Stale copy")).toBeNull();
  fireEvent.click(more());
  await card("Oldest");
  expect(
    column("Done").queryByRole("button", { name: "Show more" }),
  ).toBeNull();
  expect(
    older.mock.calls.map(([request]) => [request.spaceId, request.before]),
  ).toEqual([
    ["a", undefined],
    ["a", undefined],
    ["a", 5],
  ]);

  fireEvent.click(await card("Oldest"));
  await vi.waitFor(() => expect(openTask).toHaveBeenCalledWith(2, alpha.key));
  expect(close).toHaveBeenCalled();

  // The host has no older ones any more: none stay on screen.
  replies.a = () => boardReply([done(9, "Newest")], { closedMore: false });
  publish("a", { activationEpoch: 1, revision: 2 });
  await vi.waitFor(() => expect(screen.queryByText("Oldest")).toBeNull());
});

it("keeps one Space label, refreshes the feed and opens management from the keyboard", async () => {
  const { close } = open({ spaces: [alpha], spaceId: "a" });
  await card("Ask me");
  expect(screen.getAllByText("Alpha")).toHaveLength(1);
  expect(document.body.textContent).not.toMatch(/All Spaces|Covers 1 of 1/);
  expect(screen.getByText(/Updated just now/)).toBeTruthy();
  expect(screen.queryByText("Clean up")).toBeNull();
  replies.a = () => boardReply([task(4, "Changed")]);
  fireEvent.click(await card("Refresh"));
  await card("Changed");
  const trigger = await card("More actions");
  trigger.focus();
  trigger.scrollIntoView = vi.fn();
  fireEvent.keyDown(trigger, { key: "ArrowDown" });
  const transfer = await screen.findByRole("menuitem", {
    name: "Export or import",
  });
  await vi.waitFor(() => expect(document.activeElement).toBe(transfer));
  expect(screen.getByRole("menuitem", { name: "Clean up" })).toBeTruthy();
  fireEvent.keyDown(transfer, { key: "Escape" });
  flush();
  await vi.waitFor(() => expect(document.activeElement).toBe(trigger));
  expect(close).not.toHaveBeenCalled();
  fireEvent.pointerDown(trigger, { button: 0, pointerType: "mouse" });
  const reopened = await screen.findByRole("menuitem", {
    name: "Export or import",
  });
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole("menu")),
  );
  fireEvent.keyDown(screen.getByRole("menu"), { key: "ArrowDown" });
  await vi.waitFor(() => expect(document.activeElement).toBe(reopened));
  fireEvent.keyDown(reopened, { key: "Enter" });
  const dialog = await screen.findByRole("dialog", {
    name: "Export or import tasks",
  });
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  await vi.waitFor(() => expect(document.activeElement).toBe(trigger));
});

it("offers export without granting add or cleanup in a read-only Space", async () => {
  replies.a = () => boardReply([], { canAdd: false });
  open({ spaces: [alpha] });
  fireEvent.pointerDown(await card("More actions"), {
    button: 0,
    pointerType: "mouse",
  });
  await screen.findByRole("menuitem", { name: "Export or import" });
  expect(screen.queryByRole("menuitem", { name: "Clean up" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Add task" })).toBeNull();
});

it("labels the last known result until a fresh reply arrives", async () => {
  const done = (outcome: "passed" | "failed") =>
    boardReply([
      task(1, "Export", {
        status: "done",
        testOutcome: outcome,
        testCounts: { passed: outcome === "passed" ? 2 : 1, total: 2 },
      }),
    ]);
  replies.a = () => done("passed");
  open({ spaces: [alpha] });
  const result = await screen.findByText("2/2 tests passed");
  expect(result.className).toContain("emerald");
  connect(undefined);
  expect(result.parentElement?.textContent).toBe(
    "Last known result · 2/2 tests passed",
  );
  expect(result.className).not.toContain("emerald");
  replies.a = () => done("failed");
  connect("new");
  await screen.findByText("Failed (1/2)");
  expect(screen.queryByText(/tests passed/)).toBeNull();
});

it("retires combined evidence only on the card whose checks disappeared", async () => {
  const base = { status: "in_progress", combined: true } as const;
  replies.a = () =>
    boardReply([
      task(1, "Alpha check", {
        ...base,
        reviewResult: "passed",
        testCounts: { passed: 2, total: 2 },
      }),
    ]);
  replies.b = () => boardReply([task(1, "Beta check", base)]);
  open();
  const alphaCard = await card("Alpha check");
  const evidence = (button: HTMLElement) =>
    button.closest("li")?.querySelector("[data-task-evidence]")?.textContent;
  expect(evidence(alphaCard)).toBe(
    "Combined · Review passed · 2/2 tests passed",
  );
  const betaCard = await card("Beta check");
  expect(evidence(betaCard)).toBe("Combined · Tests not checked");
  alphaCard.focus();
  replies.a = () =>
    boardReply([task(1, "Alpha check", { ...base, revision: 2 })]);
  publish("a", { activationEpoch: 1, revision: 2 });
  await vi.waitFor(() =>
    expect(evidence(alphaCard)).toBe(
      "Combined · Previous review no longer current · Previous tests no longer current",
    ),
  );
  expect(document.activeElement).toBe(alphaCard);
  await press(/^Beta/);
  expect(evidence(await card("Beta check"))).toBe(
    "Combined · Tests not checked",
  );
  expect(screen.queryByText(/Previous/)).toBeNull();
});

it.each([
  { revision: 1, createdAt: 1000 },
  { revision: 9, createdAt: 2000 },
])("clears evidence when a Board card number is reused at %j", async (next) => {
  const base = { status: "in_progress", combined: true } as const;
  replies.a = () =>
    boardReply([
      task(2, "Export", {
        ...base,
        revision: 8,
        createdAt: 1000,
        reviewResult: "passed",
        testCounts: { passed: 4, total: 4 },
      }),
    ]);
  replies.b = () => boardReply([task(2, "Beta export", { ...base, ...next })]);
  open({ spaceId: "a" });
  const first = await card("Export");
  expect(first.closest("li")?.textContent).toContain("4/4 tests passed");
  first.focus();
  replies.a = () => boardReply([task(2, "Replacement", { ...base, ...next })]);
  publish("a", { activationEpoch: 1, revision: 9 });
  const replacement = await card("Replacement");
  expect(document.activeElement).toBe(replacement);
  const check = (button: HTMLElement) => {
    const results = button
      .closest("li")
      ?.querySelectorAll("[data-task-evidence]");
    expect(results).toHaveLength(1);
    expect(results?.[0].textContent).toBe("Combined · Tests not checked");
  };
  check(replacement);
  await press(/^Beta/);
  check(await card("Beta export"));
});

it("reports only the current page of fresh decisions and clears it on close", async () => {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 0, 96, 32),
  );
  const onVisible = vi.fn<NonNullable<BoardView["onVisible"]>>();
  const ids = () => onVisible.mock.lastCall?.[0].map((card) => card.task.id);
  replies.a = () =>
    boardReply(
      [1, 2].map((id) => task(id, `Ask ${id}`, { status: "needs_you" })),
    );
  const { unmount } = open({
    spaces: [alpha],
    view: {
      onVisible,
      column: "working",
      lists: { needs_you: { limit: 1, top: 0 } },
    },
  });
  await card("Ask 1");
  // On desktop all four columns are presented.
  expect(ids()).toEqual([1]);
  fireEvent.click(await card("Show 1 more"));
  await card("Ask 2");
  expect(ids()).toEqual([1, 2]);
  connect(undefined);
  expect(ids()).toEqual([]);
  replies.a = () =>
    boardReply([task(2, "Still asking", { status: "needs_you", revision: 2 })]);
  connect("two");
  await card("Still asking");
  expect(ids()).toEqual([2]);
  expect(onVisible.mock.lastCall?.[0][0].task.revision).toBe(2);
  unmount();
  expect(ids()).toEqual([]);
});

it("tracks scrolled decisions and ignores late intersections after a filter change", async () => {
  const observers: {
    report: (visible: boolean) => void;
    disconnect: ReturnType<typeof vi.fn>;
  }[] = [];
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      disconnect = vi.fn();
      constructor(
        private callback: (
          entries: Partial<IntersectionObserverEntry>[],
        ) => void,
      ) {}
      observe(target: Element) {
        observers.push({
          disconnect: this.disconnect,
          report: (visible) => {
            this.callback([
              {
                target,
                isIntersecting: visible,
                intersectionRatio: Number(visible),
              },
            ]);
            flush();
          },
        });
      }
    },
  );
  try {
    const onVisible = vi.fn<NonNullable<BoardView["onVisible"]>>();
    const shown = () =>
      onVisible.mock.lastCall?.[0].map((card) => card.space.spaceId);
    replies.b = () => boardReply([task(2, "Other", { status: "needs_you" })]);
    const { unmount } = open({ spaceId: "a", view: { onVisible } });
    await card("Ask me");
    const first = observers.at(-1);
    first?.report(true);
    expect(shown()).toEqual(["a"]);
    first?.report(false);
    expect(shown()).toEqual([]);
    await press(/^Beta/);
    await card("Other");
    expect(first?.disconnect).toHaveBeenCalled();
    observers.at(-1)?.report(true);
    first?.report(true);
    expect(shown()).toEqual(["b"]);
    unmount();
    observers.at(-1)?.report(true);
    expect(shown()).toEqual([]);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("counts every active run in a Space and keeps the card when the newest finishes", async () => {
  let activeRuns = 2;
  replies.a = () =>
    boardReply(
      [
        task(1, "Export", {
          status: "in_progress",
          activeRuns,
          revision: 3 - activeRuns,
          run: { active: activeRuns === 2, startedAt: 1 },
          agent: { name: "New", provider: "codex" },
        }),
      ],
      { canAdd: false, canSetStatus: false },
    );
  replies.b = () => boardReply([task(1, "Other", running(1))]);
  const { setSpaces } = open();
  const title = await card("Export");
  await card("Other");
  expect(screen.getByText("3 active runs")).toBeTruthy();
  await press(/^Alpha/);
  expect(screen.getByText("2 active runs")).toBeTruthy();
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "Filter by Space: Alpha" }),
    ),
  );
  title.focus();
  activeRuns = 1;
  publish("a", { activationEpoch: 1, revision: 2 });
  await screen.findByText("1 active run");
  expect(column("Working").getByText("Still running")).toBeTruthy();
  expect(document.activeElement).toBe(title);
  activeRuns = 0;
  publish("a", { activationEpoch: 1, revision: 3 });
  await screen.findByText("0 active runs");
  expect(column("Working").queryByText("Still running")).toBeNull();
  expect(column("Working").getByText(/^New ·/)).toBeTruthy();
  expect(document.activeElement).toBe(title);
  await press(/^All Spaces/);
  await screen.findByText("1 active run");
  setSpaces([alpha]);
  flush();
  await screen.findByText("0 active runs");
});
