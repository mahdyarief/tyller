// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { createSession } from "../workerSession";
import { reply } from "../coordinator-chat/fixtures";
import type { WorkerRequest } from "../workerSessionModel";

vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => "online",
  useTopic: (name: string) => name.startsWith("chat:") ? {
    get value() { return {activationEpoch:4, generation:2, revision:revision()}; },
  } : {},
}));
vi.mock("../coordinator-chat/chatRequest", () => ({
  chatRequest: async () => {
    const data = reply({engine:revision() === 2 ? "codex" : "freebuff"});
    data.snapshot.change.revision = revision();
    return data;
  },
}));
const [revision,publish] = createSignal(1);
afterEach(cleanup);

it("follows another device's selection and returns to the same terminal at phone width", async () => {
  const send = vi.fn(async (_request: WorkerRequest) => ({
    mcp:true, canStartFreebuff:true,
    coordinatorState:{state:"running" as const, provider:"freebuff",tabId:17},
  }));
  const insert = vi.fn();
  render(() => <div style={{width:"390px",height:"410px"}}>
    <CoordinatorChat spaceId="a" activationEpoch={4} session={createSession({
      spaceId:"a", activationEpoch:4, bootId:"test", send, insert,
      terminal:id => <span>Terminal {id}</span>,
    })} />
  </div>);
  await screen.findByText("Terminal 17");
  expect(screen.queryByRole("textbox")).toBeNull();
  fireEvent.click(screen.getByRole("button",{name:/History/}));
  await waitFor(() => expect(screen.getByRole("log")).toBeTruthy());
  fireEvent.click(screen.getByRole("button",{name:/Terminal/}));
  await screen.findByText("Terminal 17");
  publish(2);
  await screen.findByRole("textbox");
  publish(3);
  await screen.findByText("Terminal 17");
  expect(send.mock.calls.every(([r]) => r.kind === "list")).toBe(true);
  expect(insert).not.toHaveBeenCalled();
});
