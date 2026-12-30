// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import TaskActivity from "../TaskActivity";
import type { WorkerSession } from "../WorkerPanel";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
beforeEach(() => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("reduced-motion"),
  }));
  vi.stubGlobal("scrollTo", vi.fn());
});
afterEach(() => {
  cleanup();
  request.mockReset();
  vi.unstubAllGlobals();
});
const destination = { spaceId: "s", activationEpoch: 1 };
const archived = { ...destination, chatId: "archived" };
const origin = { entry: 8, seq: 77, turn: "first" };
const message = {
  ...origin,
  request: "comment/1/img",
  item: { kind: "user", text: "Original post", images: ["one", "two"] },
};
function show(source = origin, kind = "comment", key = "img") {
  const [scope, set] = createSignal(destination);
  const session = {
    get scope() {
      return scope();
    },
    props: {},
  } as unknown as WorkerSession;
  const entry = {
    id: 8,
    kind,
    key,
    images: 2,
    by: "person",
    at: 1000,
    text: "Short excerpt",
  };
  const activity = {
    task: 1,
    entries: [entry],
    earlier: false,
    sources: [source],
  };
  request.mockResolvedValueOnce({ kind: "activity", activity } as never);
  render(() => (
    <TaskActivity
      task={{ id: 1, title: "Export", status: "waiting", revision: 1 }}
      session={session}
    />
  ));
  return set;
}
const link = () =>
  screen.findByRole("button", { name: "Open original message with 2 images" });
it("opens only the original message on request with its two existing images", async () => {
  show();
  const button = await link();
  expect(request).toHaveBeenCalledTimes(1);
  request.mockResolvedValueOnce({ kind: "located", chatId: archived.chatId });
  request.mockResolvedValueOnce({
    kind: "page",
    page: { records: [{ ...message, seq: 76, turn: "other" }, message] },
  } as never);
  request.mockRejectedValue(new Error("unavailable"));
  button.focus();
  fireEvent.click(button);
  expect(await screen.findByText(/Original post/)).toBeTruthy();
  expect(request).toHaveBeenNthCalledWith(2, {
    ...destination,
    action: { kind: "locateMessage", seq: 77, turn: "first" },
  });
  expect(request).toHaveBeenNthCalledWith(3, {
    ...archived,
    action: { kind: "page", before: 78 },
  });
  await waitFor(() =>
    expect(screen.getAllByText("Image unavailable")).toHaveLength(2),
  );
  for (const id of ["one", "two"])
    expect(request).toHaveBeenCalledWith({
      ...archived,
      action: { kind: "readImage", turn: "first", id },
    });
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  await waitFor(() => expect(document.activeElement).toBe(button));
});
it.each([
  [],
  [{ ...message, turn: "other" }],
  [{ ...message, request: "comment/2/img" }],
  [{ ...message, seq: 76 }],
])("declines a missing or mismatched source %#", async (...rows) => {
  show();
  request.mockResolvedValueOnce({ kind: "located", chatId: archived.chatId });
  request.mockResolvedValueOnce({
    kind: "page",
    page: { records: rows },
  } as never);
  fireEvent.click(await link());
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(request).toHaveBeenCalledTimes(3);
  expect(screen.queryByText(/Original post/)).toBeNull();
});
it("discards an outstanding response after a Space switch", async () => {
  const move = show();
  request.mockResolvedValueOnce({ kind: "located", chatId: archived.chatId });
  let finish!: (reply: never) => void;
  request.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  fireEvent.click(await link());
  await waitFor(() => expect(request).toHaveBeenCalledTimes(3));
  move({ ...destination, spaceId: "other" });
  flush();
  finish({ kind: "page", page: { records: [message] } } as never);
  await waitFor(() => expect(screen.queryByText("Short excerpt")).toBeNull());
  expect(screen.queryByText(/Original post/)).toBeNull();
  expect(request.mock.calls.some(([r]) => r.action.kind === "readImage")).toBe(
    false,
  );
});

it("opens an answer attachment from its archived chat without changing the active destination", async () => {
  const key = "answer/1/15";
  show(origin, "answer", key);
  request.mockResolvedValueOnce({ kind: "located", chatId: archived.chatId });
  request.mockResolvedValueOnce({
    kind: "page",
    page: { records: [{ ...message, request: key }] },
  });
  request.mockRejectedValue(new Error("unavailable"));
  fireEvent.click(await link());
  await screen.findByText(/Original post/);
  await waitFor(() => expect(request).toHaveBeenCalledTimes(5));
  expect(
    request.mock.calls.slice(2).map(([r]) => [r.chatId, r.action.kind]),
  ).toEqual([
    ["archived", "page"],
    ["archived", "readImage"],
    ["archived", "readImage"],
  ]);
});

it.each([{ spaceId: "other" }, { activationEpoch: 3 }])(
  "drops a late locator after the target changes %#",
  async (patch) => {
    const move = show();
    let resolve!: (reply: unknown) => void;
    request.mockImplementationOnce(
      () =>
        new Promise((done) => {
          resolve = done;
        }),
    );
    fireEvent.click(await link());
    await waitFor(() => expect(request).toHaveBeenCalledTimes(2));
    move({ ...destination, ...patch });
    flush();
    resolve({ kind: "located", chatId: "archived" });
    await waitFor(() => expect(screen.queryByText("Short excerpt")).toBeNull());
    expect(request.mock.calls.some(([r]) => r.action.kind === "page")).toBe(
      false,
    );
  },
);

it("never falls back to the current page when the host cannot locate the original", async () => {
  show();
  request.mockRejectedValueOnce(new Error("stale_context"));
  fireEvent.click(await link());
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(request).toHaveBeenCalledTimes(2);
});
