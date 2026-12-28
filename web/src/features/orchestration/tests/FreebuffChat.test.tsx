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
    coordinatorState:{state:"running" as const, provider:"freebuff",tabId:17,canStop:true},
  }));
  const insert = vi.fn();
  const [focus,setFocus] = createSignal(1);
  const release = vi.fn();
  const embedTerminal = vi.fn(() => release);
  const closeTerminal = vi.fn();
  render(() => {
    const session = createSession({
      spaceId:"a", activationEpoch:4, bootId:"test", send, insert, embedTerminal, closeTerminal,
      terminal:id => <span>Terminal {id}</span>,
    });
    return <div style={{width:"390px",height:"410px"}}>
      <CoordinatorChat focused={focus()} spaceId="a" activationEpoch={4} session={session} />
    </div>;
  });
  await screen.findByText("Terminal 17");
  expect(screen.queryByRole("textbox")).toBeNull();
  await waitFor(() => expect(embedTerminal).toHaveBeenCalledWith(17));
  expect(document.querySelector(".coordinator-composer")).toBeNull();
  expect(screen.getByText("Close terminal").parentElement?.textContent).toContain("Freebuff");
  fireEvent.click(screen.getByRole("button",{name:/History/}));
  await waitFor(() => expect(screen.getByRole("log")).toBeTruthy());
  expect(document.querySelector(".coordinator-composer")).toBeNull();
  expect(screen.getByText("Close terminal").parentElement?.textContent).toContain("Freebuff");
  fireEvent.click(screen.getByRole("button",{name:/Terminal/}));
  await screen.findByText("Terminal 17");
  publish(2);
  await screen.findByRole("textbox");
  expect(release).toHaveBeenCalledOnce();
  expect(closeTerminal).not.toHaveBeenCalled();
  publish(3);
  await screen.findByText("Terminal 17");
  expect(embedTerminal).toHaveBeenCalledTimes(2);
  setFocus(0);
  await waitFor(() => expect(release).toHaveBeenCalledTimes(2));
  setFocus(2);
  await waitFor(() => expect(embedTerminal).toHaveBeenCalledTimes(3));
  fireEvent.click(screen.getByText("Close terminal"));
  expect(closeTerminal).toHaveBeenCalledWith(17);
  expect(send.mock.calls.every(([r]) => r.kind === "list")).toBe(true);
  expect(insert).not.toHaveBeenCalled();
});
