// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { record, reply } from "./fixtures";

const request = vi.hoisted(() => vi.fn());
const [connection, connect] = createSignal("first");
const [revision, publish] = createSignal(3);
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({
    get value() { return revision() > 3 ? { activationEpoch: 4, generation: 2, revision: revision() } : undefined; },
  }),
  useStateStreamToken: () => connection,
}));
afterEach(cleanup);

it("keeps older rows while streaming, then reconnects without replaying completion", async () => {
  let finish!: (value: unknown) => void;
  const older = new Promise(resolve => { finish = resolve; });
  const change = { activationEpoch: 4, generation: 2, revision: 3 };
  const first = record(3, "Laporan", true);
  const final = record(4, " selesai");
  const done = record(5, "");
  done.item = { kind: "turn", state: "completed", reason: null };
  const intro = { ...record(2, "Welcome"), turn: "intro" };
  const initial = reply({ change, page: { records: [intro, first], nextBefore: 2 } });
  const result = reply({ change: { ...change, revision: 5 }, state: "completed",
    page: { records: [final, done], nextBefore: 2 } });
  request.mockResolvedValueOnce({ ...initial, cursor: "a" })
    .mockReturnValueOnce(older)
    .mockResolvedValueOnce({ ...result, cursor: "b", delta: { base: "a", keep: [2], prefix: [3, 4] } })
    .mockResolvedValue(reply({ ...result.snapshot, page: { records: [record(5, "Reconnected")], nextBefore: null } }));
  render(() => <CoordinatorChat spaceId="test" activationEpoch={4} />);
  await screen.findByText("Laporan");
  fireEvent.click(screen.getByText("Load earlier messages"));
  publish(5);
  flush();
  await screen.findByText("Laporan selesai");
  expect(request.mock.calls[2][0].action).toEqual({ kind: "updates", cursor: "a" });
  await screen.findByText("Coordinator reply complete.");
  finish({ kind: "page", page: { records: [{ ...record(1, "Older"), turn: "old" }], nextBefore: null } });
  await screen.findByText("Older");
  expect(screen.getByRole("log").textContent).toMatch(/Older.*Welcome.*Laporan selesai/);
  connect("second");
  flush();
  await waitFor(() => expect(request.mock.calls.at(-1)?.[0].action).toEqual({ kind: "snapshot" }));
  await screen.findByText("Reconnected");
  expect(screen.queryByText("Coordinator reply complete.")).toBeNull();
});
