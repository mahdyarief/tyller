// @vitest-environment jsdom
import type { LookStatus_Serialize as LookStatus } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { ChatSettings, type LookControls, LookSettings } from "./ChatSettings";
import { reply } from "./fixtures";

const chat = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: chat } }));
vi.mock("@/core/state", () => ({ useTopic: () => ({}), useStateStreamToken: () => () => "open" }));

afterEach(cleanup);
const offer = { task: 4, revision: 2, title: "<b>Review</b> the fix", why: "Quiet for 9 days", request: "Please review task 4" };
const base: LookStatus = { available: true, enabled: false, running: false, focus: "", next: 1_772_442_000, last: null, offers: [] };

function controls(look: Partial<LookStatus> = {}, canManage = true): LookControls {
  return {
    wake: { enabled: false, paused: null, hourly: 12, daily: 48, hourUsed: 3, dayUsed: 50, canManage, look: { ...base, ...look } },
    request: vi.fn().mockResolvedValue({ kind: "changed" }),
    refresh: vi.fn(),
    edit: vi.fn(),
    openTasks: vi.fn(),
  };
}
function panel(look: Partial<LookStatus> = {}, extra: Partial<LookControls> = {}, canManage = true) {
  const props = { ...controls(look, canManage), ...extra };
  const close = vi.fn();
  render(() => <LookSettings {...props} close={close} />);
  return { ...props, close };
}

it("shows cost, next time and the shared allowance before it is turned on", () => {
  const { request } = panel();
  expect(screen.getByText(/uses one model turn, by hand or on schedule, even when it finds nothing/)).toBeTruthy();
  expect(screen.getByText(/if turned on/)).toBeTruthy();
  expect(screen.getByText(/9 this hour · 0 today/)).toBeTruthy();
  expect(screen.getByText("Never")).toBeTruthy();
  expect(request).not.toHaveBeenCalled();
});

it("turns on with the focus that was typed", async () => {
  const { request, refresh } = panel();
  fireEvent.input(screen.getByLabelText(/What to look for/), { target: { value: "Reviews" } });
  await screen.findByText("Save focus");
  fireEvent.click(screen.getByLabelText(/weekdays at 09:00/));
  await waitFor(() => expect(request).toHaveBeenCalledWith({ kind: "look", edit: { kind: "set", enabled: true, focus: "Reviews" } }));
  await waitFor(() => expect(refresh).toHaveBeenCalledTimes(2));
});

it("looks once by hand and reports a refusal", async () => {
  const { request } = panel({}, { request: vi.fn().mockRejectedValue(new Error("stale_context")) });
  fireEvent.click(screen.getByText("Look now"));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(request).toHaveBeenCalledExactlyOnceWith({ kind: "look", edit: { kind: "now" } });
});

it("opens a draft, never sends, and keeps hostile text as text", async () => {
  const { edit, request, close, openTasks } = panel({ offers: [offer] });
  expect(screen.getByText("<b>Review</b> the fix")).toBeTruthy();
  fireEvent.click(screen.getByText("Edit as draft"));
  await waitFor(() => expect(edit).toHaveBeenCalledExactlyOnceWith("Please review task 4"));
  expect(close).toHaveBeenCalledOnce();
  expect(request).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText(/Task #/));
  expect(openTasks).toHaveBeenCalledOnce();
});

it("dismisses a suggestion at its revision", async () => {
  const { request } = panel({ offers: [offer] });
  fireEvent.click(screen.getByText("Dismiss"));
  await waitFor(() => expect(request).toHaveBeenCalledWith({ kind: "look", edit: { kind: "dismiss", task: 4, revision: 2 } }));
});

it("hides a suggestion whose task changed or closed", () => {
  panel({ offers: [offer, { ...offer, task: 5, title: "Closed" }] }, { tasks: () => [{ id: 4, revision: 3 }] });
  expect(screen.queryByText("Edit as draft")).toBeNull();
});

it("gives viewers the result without controls that spend", () => {
  panel({ last: { at: 1_772_442_000, text: "Nothing to suggest" } }, {}, false);
  expect(screen.getByText(/Nothing to suggest/)).toBeTruthy();
  expect(screen.getByText("Look now").closest("button")?.disabled).toBe(true);
  expect((screen.getByLabelText(/weekdays at 09:00/) as HTMLInputElement).disabled).toBe(true);
});

it("explains an agent that cannot look, and still lets it be turned off", () => {
  panel({ available: false, enabled: true });
  expect(screen.getByText(/Not available with this agent/)).toBeTruthy();
  expect(screen.getByText("Look now").closest("button")?.disabled).toBe(true);
  expect((screen.getByLabelText(/weekdays at 09:00/) as HTMLInputElement).disabled).toBe(false);
});

it("checks for the end only while a look runs", () => {
  vi.useFakeTimers();
  try {
    const idle = panel();
    vi.advanceTimersByTime(9000);
    expect(idle.refresh).toHaveBeenCalledOnce();
    cleanup();
    const { refresh } = panel({ running: true });
    vi.advanceTimersByTime(6000);
    expect(refresh).toHaveBeenCalledTimes(3);
    cleanup();
    vi.advanceTimersByTime(9000);
    expect(refresh).toHaveBeenCalledTimes(3);
  } finally {
    vi.useRealTimers();
  }
});

it("offers the panel from the chat settings only when the host supports it", async () => {
  const view = (look?: LookControls) => render(() => <ChatSettings active memory={vi.fn()} advanced={() => null} look={look} />);
  view();
  fireEvent.click(screen.getByLabelText("Chat settings"));
  expect(await screen.findByText("Memory")).toBeTruthy();
  expect(screen.queryByText("Look around…")).toBeNull();
  cleanup();
  view(controls({ offers: [offer] }));
  fireEvent.click(screen.getByLabelText("Chat settings"));
  fireEvent.click(await screen.findByText("1 waiting"));
  expect(await screen.findByText("Edit as draft")).toBeTruthy();
});

it("runs from the chat and adds the suggestion to the message being typed", async () => {
  const status = { ...controls({ offers: [offer] }).wake, look: { ...base, offers: [offer] } };
  chat.mockImplementation(async ({ action }) => action.kind === "look" ? { kind: "changed" } : { ...reply(), wake: status });
  render(() => <CoordinatorChat spaceId="look" activationEpoch={4} />);
  const input = (await screen.findByRole("textbox")) as HTMLTextAreaElement;
  fireEvent.input(input, { target: { value: "My own words" } });
  fireEvent.click(screen.getByLabelText("Chat settings"));
  fireEvent.click(await screen.findByText("Look around…"));
  const dialog = within(await screen.findByRole("dialog", { name: "Look around" }));
  fireEvent.click(dialog.getByText("Look now"));
  await waitFor(() => expect(chat).toHaveBeenCalledWith(expect.objectContaining({ action: { kind: "look", edit: { kind: "now" } } })));
  fireEvent.click(dialog.getByText("Edit as draft"));
  await waitFor(() => expect(input.value).toBe("My own words\n\nPlease review task 4"));
  await waitFor(() => expect(document.activeElement).toBe(input));
  // A copy without a role stays for the exit animation.
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(chat.mock.calls.some(([{ action }]) => action.kind === "sendMessage")).toBe(false);
});
