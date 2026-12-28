// @vitest-environment jsdom
import { choose } from "@/ui/tests/choose";
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BoardReply, BoardSpace } from "../boardRequests";
import TaskBoard from "../TaskBoard";
import { boardReply, space, task } from "./fixtures";

type Topic = { activationEpoch: number; revision: number };
const topics = vi.hoisted(() => ({
  read: (_name: string): unknown => undefined,
  held: new Map<string, number>(),
}));
vi.mock("@/core/state", async () => {
  const { onCleanup } = await import("solid-js");
  return {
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
let publish: (id: string, topic: Topic) => void;
let replies: Record<string, () => Promise<BoardReply> | BoardReply>;
const add = vi.fn();
const reads = vi.fn();

beforeEach(() => {
  const [store, setStore] = createSignal<Record<string, Topic>>({});
  topics.read = (name) => store()[name];
  topics.held.clear();
  publish = (id, topic) => {
    setStore((previous) => ({ ...previous, [`workers:${id}`]: topic }));
    flush();
  };
  reads.mockReset();
  add.mockReset();
  replies = {
    a: () => boardReply([task(1, "Alpha plan"), task(2, "Ask me", { status: "needs_you", attention: "question", note: "Keep the column?" })]),
    b: () => boardReply([task(1, "Beta plan")]),
  };
});
afterEach(() => {
  cleanup();
  // A closed dialog leaves an inert copy for its exit animation.
  document.body.replaceChildren();
});

function open(more: { spaces?: BoardSpace[]; spaceId?: string } = {}) {
  const [spaces, setSpaces] = createSignal(more.spaces ?? [alpha, beta]);
  const [currentKey, setCurrentKey] = createSignal(alpha.key);
  const calls = { switchSpace: vi.fn(), openTask: vi.fn(), close: vi.fn() };
  const send = async (request: { kind: string; spaceId: string }) => {
    if (request.kind === "addTask") return add(request);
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
      send={send as never}
      {...calls}
    />
  ));
  return { ...calls, ...view, setSpaces, setCurrentKey };
}
const column = (name: string) => within(screen.getByRole("region", { name }));
const card = (name: string) => screen.findByRole("button", { name });

it("starts with the given Space and shows all with one press", async () => {
  open({ spaceId: "a" });
  await card("Alpha plan");
  expect(reads.mock.calls).toEqual([["a"]]);
  expect(topics.held.get("workers:b")).toBeUndefined();
  expect(column("Backlog").queryByText("Alpha")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "All Spaces" }));
  await card("Beta plan");
  expect(column("Backlog").getAllByRole("listitem")).toHaveLength(2);
  expect(column("Backlog").getByText("Alpha")).toBeTruthy();
  expect(column("Backlog").getByText("Beta")).toBeTruthy();
  await choose(screen.getByRole("button", { name: "Show All Spaces" }), "Beta");
  await vi.waitFor(() => expect(screen.queryByText("Alpha plan")).toBeNull());
  expect(topics.held.get("workers:a")).toBe(0);
});

it("drops a revoked Space at once, also with a reply on its way", async () => {
  let answer!: (reply: BoardReply) => void;
  replies.b = () => new Promise((resolve) => { answer = resolve; });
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
  for (const revision of [1, 2, 3]) publish("a", { activationEpoch: 1, revision });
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
  expect((await screen.findByRole("status")).textContent).toContain("Loading tasks");
  expect((await screen.findByRole("alert")).textContent).toContain("Alpha could not be read");
  expect(screen.queryByText("No tasks yet.")).toBeNull();
  replies.a = () => boardReply([]);
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  await screen.findByText("No tasks yet.");
  expect(screen.queryByRole("alert")).toBeNull();
  replies.a = () => Promise.reject({ code: "forbidden", message: "not granted" });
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
  await vi.waitFor(() => expect(openTask).toHaveBeenCalledWith(1));
  expect(close).toHaveBeenCalledTimes(1);
});

it("opens a card of the shown Space without a switch", async () => {
  const { switchSpace, openTask } = open();
  fireEvent.click(await card("Ask me"));
  flush();
  await vi.waitFor(() => expect(openTask).toHaveBeenCalledWith(2));
  expect(switchSpace).not.toHaveBeenCalled();
});

async function openForm() {
  fireEvent.click(await screen.findByRole("button", { name: "Add task" }));
  flush();
  return within(screen.getByRole("form", { name: "Add a task to the backlog" }));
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
  expect(form.getByRole("alert").textContent).toBe("Choose a Space for the task.");
  expect(add).not.toHaveBeenCalled();
  add.mockResolvedValue({ ...boardReply([task(1, "Beta plan"), task(2, "Export")]), added: 2 });
  await choose(form.getByRole("button", { name: /^Space/ }), "Beta");
  submit();
  await card("Export");
  expect(add.mock.calls[0][0]).toMatchObject({ kind: "addTask", spaceId: "b", title: "Export" });
  expect(add.mock.calls[0][0]).not.toHaveProperty("note");
});

it("sends one task for a double submit and the same id for a retry", async () => {
  open({ spaceId: "a" });
  const form = await openForm();
  let fail!: (error: unknown) => void;
  add.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
  type(form.getByLabelText("Title"), "Export");
  type(form.getByLabelText("Note"), "As CSV");
  fireEvent.submit(screen.getByRole("form"));
  fireEvent.submit(screen.getByRole("form"));
  flush();
  expect(add).toHaveBeenCalledTimes(1);
  expect(form.getByLabelText("Title")).toHaveProperty("disabled", true);
  expect(form.getByRole("button", { name: "Adding…" })).toHaveProperty("disabled", true);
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
  expect((await form.findByRole("alert")).textContent).toMatch(/^Alpha is full\./);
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
  expect(close).not.toHaveBeenCalled();
  fireEvent.keyDown(document.body, { key: "Escape" });
  flush();
  expect(close).toHaveBeenCalled();
});

it("names the agent and its provider only on a card with a run", async () => {
  replies.a = () => boardReply([
    task(1, "Alpha plan"),
    task(2, "Build it", {
      status: "in_progress",
      agent: { name: "worker-1", provider: "claude", model: "opus", role: "builder", coordinator: true },
    }),
    task(3, "Check it", { status: "done", agent: { name: "worker-2", provider: "codex" } }),
  ]);
  open({ spaceId: "a" });
  const running = await card("Build it");
  const line = column("Working").getByText(/^worker-1 · claude/i);
  expect(line.className).toContain("truncate");
  expect(line.parentElement?.title).toBe("opus · builder · Directed by the coordinator");
  expect(line.parentElement?.querySelector("svg, img")).toBeTruthy();
  expect(running.getAttribute("aria-describedby")).toContain(line.parentElement?.id);
  expect(column("Done").getByText(/^worker-2 · codex/i)).toBeTruthy();
  expect(column("Backlog").getByRole("listitem").textContent).not.toContain("·");
});
