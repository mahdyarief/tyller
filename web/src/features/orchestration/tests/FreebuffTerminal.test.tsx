// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { FreebuffTerminal } from "../FreebuffTerminal";
import { createSession } from "../workerSession";
import type { WorkerRequest, WorkerResult } from "../workerSessionModel";

vi.mock("@/core/state", () => ({ useTopic: () => ({}) }));
afterEach(cleanup);

function mount(data: WorkerResult) {
  const focus = vi.fn();
  const insert = vi.fn();
  const send = vi.fn(async (r: WorkerRequest) => r.kind === "list" ? data : { tabId: 7 });
  render(() => <FreebuffTerminal session={createSession({
    terminal: (id: number) => <span>Pane {id}</span>, spaceId: "a", activationEpoch: 2, bootId: "fixture", focus, insert, send,
  })} />);
  return { focus, insert, send };
}

it("starts once in this activation and never focuses a separate tab", async () => {
  const { focus, insert, send } = mount({ canStartFreebuff: true, mcp: true });
  const button = await screen.findByText("Start Freebuff");
  expect(await screen.findByText(/read-only copy/)).toBeTruthy();
  fireEvent.click(button);
  fireEvent.click(button);
  await waitFor(() => expect(send.mock.calls.length).toBeGreaterThan(1));
  expect(focus).not.toHaveBeenCalled();
  expect(send.mock.calls.map(([r]) => r).filter(r => r.kind !== "list")).toEqual([{
    spaceId: "a", bootId: "fixture", activationEpoch: 2, kind: "startCoordinator",
    provider: "freebuff", command: "freebuff", requestId: expect.any(String),
  }]);
  expect(insert).not.toHaveBeenCalled();
});

it("returns to a running terminal without starting or typing", async () => {
  const { focus, send, insert } = mount({ canStartFreebuff: true, mcp: true,
    coordinatorState: { state: "running", tabId: 4, provider: "freebuff", paste: "manual" },
  });
  await screen.findByText("Pane 4");
  expect(focus).not.toHaveBeenCalled();
  expect(send.mock.calls.every(([r]) => r.kind === "list")).toBe(true);
  expect(insert).not.toHaveBeenCalled();
});

it("does not turn on Space tools or replace another terminal", async () => {
  const { send } = mount({ canStartFreebuff: true, mcp: false });
  const button = await screen.findByText("Start Freebuff");
  expect(screen.getByText(/Turn on Space tools/)).toBeTruthy();
  expect((button as HTMLButtonElement).disabled).toBe(true);
  expect(send.mock.calls.every(([r]) => r.kind === "list")).toBe(true);
});

it("only starts again on an explicit click after exit", async () => {
  const {send} = mount({canStartFreebuff:true, mcp:true,
    coordinatorState:{state:"ended", provider:"freebuff", tabId:4}});
  await screen.findByText(/read-only copy/);
  expect(send.mock.calls.every(([r]) => r.kind === "list")).toBe(true);
  fireEvent.click(screen.getByText("Start Freebuff"));
  await waitFor(() => expect(send.mock.calls.filter(([r]) => r.kind === "startCoordinator")).toHaveLength(1));
});
