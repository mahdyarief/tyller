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
    spaceId: "a", activationEpoch: 2, bootId: "fixture", focus, insert, send,
  })} />);
  return { focus, insert, send };
}

it("starts once in this activation and only focuses the new terminal", async () => {
  const { focus, insert, send } = mount({ canStartFreebuff: true, mcp: true });
  const button = await screen.findByText("Open Freebuff terminal");
  expect(screen.getByText(/It cannot save memory/)).toBeTruthy();
  fireEvent.click(button);
  fireEvent.click(button);
  await waitFor(() => expect(focus).toHaveBeenCalledWith(7));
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
  fireEvent.click(await screen.findByText("Return to Freebuff"));
  expect(focus).toHaveBeenCalledWith(4);
  expect(send.mock.calls.every(([r]) => r.kind === "list")).toBe(true);
  expect(insert).not.toHaveBeenCalled();
});

it("does not turn on Space tools or replace another terminal", async () => {
  const { send } = mount({ canStartFreebuff: true, mcp: false });
  const button = await screen.findByText("Open Freebuff terminal");
  expect(screen.getByText(/Turn on Space tools/)).toBeTruthy();
  expect((button as HTMLButtonElement).disabled).toBe(true);
  expect(send.mock.calls.every(([r]) => r.kind === "list")).toBe(true);
});
