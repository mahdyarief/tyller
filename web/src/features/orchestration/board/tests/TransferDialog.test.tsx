// @vitest-environment jsdom
import { choose } from "@/ui/tests/choose";
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { type BoardSpace, createBoardRequests } from "../boardRequests";
import TransferDialog from "../TransferDialog";
import { writeTasks } from "../transfer";
import { space } from "./fixtures";

const save = vi.hoisted(() => vi.fn(async (_text: string, name: string, _type: string) => name));
vi.mock("@/lib/saveText", () => ({ saveText: save }));

const alpha = space("a", "Alpha");
const beta = space("b", "Beta");
const send = vi.fn();
beforeEach(() => {
  send.mockReset();
  save.mockClear();
});
afterEach(() => {
  cleanup();
  document.body.replaceChildren();
});

const open = (more: { spaces?: BoardSpace[]; addable?: BoardSpace[]; unread?: number } = {}) =>
  render(() => (
    <TransferDialog
      spaces={more.spaces ?? [alpha, beta]}
      addable={more.addable ?? [alpha, beta]}
      unread={more.unread ?? 0}
      requests={createBoardRequests(send)}
      close={() => {}}
    />
  ));
const row = (id: number, title: string) => ({
  id, title, note: "", status: "done", createdAt: 0, updatedAt: 0,
});
const button = (name: string | RegExp) => screen.getByRole("button", { name }) as HTMLButtonElement;
async function pick(text: string, name = "tasks.json") {
  const file = new File([text], name);
  // jsdom has no File.text.
  Object.defineProperty(file, "text", { value: async () => text });
  const input = await screen.findByLabelText("Task file");
  Object.defineProperty(input, "files", { value: [file], configurable: true });
  fireEvent.change(input);
}
const added = () => within(screen.getByRole("list", { name: "What is added" }));
const file = writeTasks("json", [
  { space: { spaceId: "a", name: "Alpha" }, tasks: [row(1, "One"), row(2, "Two")] },
  { space: { spaceId: "gone", name: "Old Space" }, tasks: [row(1, "Three")] },
]);

it("saves every page of the shown Spaces in one file", async () => {
  send.mockImplementation(async ({ spaceId, before }) => {
    if (spaceId === "b") return { tasks: [row(1, "B1")] };
    return before ? { tasks: [row(1, "A1")] } : { tasks: [row(3, "A3"), row(2, "A2")], next: 2 };
  });
  open({ unread: 1 });
  await screen.findByText(/1 Space could not be read/);
  fireEvent.click(button("Export"));
  await screen.findByText(/^Saved 4 tasks to tyller-tasks-[\d-]+\.csv\.$/);
  const [text, , type] = save.mock.calls[0];
  expect(type).toBe("text/csv");
  expect(text.match(/A1|A2|A3|B1/g)).toEqual(["A1", "A2", "A3", "B1"]);
  expect(send.mock.calls.every(([request]) => request.kind === "exportTasks")).toBe(true);
});

it("saves nothing when a Space cannot be read to its end", async () => {
  send.mockImplementation(async ({ spaceId }) => {
    if (spaceId === "b") throw { code: "forbidden", message: "unavailable" };
    return { tasks: [row(1, "A1")] };
  });
  open();
  fireEvent.click(await screen.findByRole("button", { name: "Export" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(/^Nothing was saved\./);
  expect(save).not.toHaveBeenCalled();
});

it("asks where an unknown Space goes, previews, and imports only on the button", async () => {
  send.mockImplementation(async ({ rows, spaceId }) => ({
    count: rows.length, duplicates: spaceId === "a" ? 1 : 0, room: 200,
    invalid: spaceId === "b" ? [{ index: 0, field: "title" }] : [],
  }));
  open();
  await pick(file);
  await vi.waitFor(() => expect(added().getByText(/2 tasks to add · 1 already there/)).toBeTruthy());
  expect(button("Import 2 tasks").disabled).toBe(true);
  await choose(button(/^Space for the tasks of Old Space/), "Beta");
  await vi.waitFor(() => expect(added().getByText(/Row 2|Row 3/)).toBeTruthy());
  expect(send.mock.calls.every(([request]) => request.apply === false)).toBe(true);
  send.mockClear();
  fireEvent.click(button("Import 3 tasks"));
  await vi.waitFor(() => expect(added().getByText("Added 1 task.", { exact: false })).toBeTruthy());
  expect(send.mock.calls.map(([r]) => [r.spaceId, r.apply, r.rows])).toEqual([
    ["a", true, [{ title: "One", note: "" }, { title: "Two", note: "" }]],
    ["b", true, [{ title: "Three", note: "" }]],
  ]);
  expect(screen.queryByRole("button", { name: /^Import/ })).toBeNull();
});

it("leaves a full Space alone, imports the other and reports a failure per Space", async () => {
  send.mockImplementation(async ({ rows, spaceId, apply }) => {
    if (apply) throw { code: "forbidden", message: "queue_full" };
    return { count: rows.length, duplicates: 0, invalid: [], room: spaceId === "a" ? 1 : 200 };
  });
  open();
  await pick(file);
  await vi.waitFor(() => expect(added().getByText(/2 tasks, but only 1 more fit here/)).toBeTruthy());
  await choose(button(/^Space for the tasks of Old Space/), "Beta");
  await vi.waitFor(() => expect(button("Import 1 task").disabled).toBe(false));
  send.mockClear();
  fireEvent.click(button("Import 1 task"));
  await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(1));
  expect(send.mock.calls[0][0].spaceId).toBe("b");
  flush();
  await vi.waitFor(() => expect(added().queryByText(/Added/)).toBeNull());
  // Nothing was added, so the person may try again.
  await vi.waitFor(() => expect(button("Import 1 task").disabled).toBe(false));
});

it("sends nothing for another file or without the right to add", async () => {
  const view = open();
  await pick("hello");
  expect((await screen.findByRole("alert")).textContent).toContain("not a task file");
  expect(send).not.toHaveBeenCalled();
  view.unmount();
  open({ addable: [] });
  await screen.findByText("You cannot add tasks in any Space here.");
  expect(screen.queryByRole("button", { name: "Choose file" })).toBeNull();
});
