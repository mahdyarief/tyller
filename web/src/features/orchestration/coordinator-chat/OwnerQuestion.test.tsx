import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { WorkerSession } from "../WorkerPanel";
import type { TaskItem } from "../workerSessionModel";
import { chatRequest } from "./chatRequest";
import { record } from "./fixtures";
import { rows } from "./history";
import { OwnerQuestion, ownerQuestions } from "./OwnerQuestion";

vi.mock("./chatRequest", () => ({ chatRequest: vi.fn() }));
const send = vi.mocked(chatRequest);
const scope = { spaceId: "work", activationEpoch: 7 };
const snapshot = {
  kind: "snapshot", access: { ready: true, choiceRevision: 1, rights: {} },
  snapshot: { available: true, canAssign: true, readOnly: false, change: { generation: 1 } },
} as never;
/** The composer first reads the chat; everything else gets this. */
const answers = (reply: () => Promise<unknown>) =>
  send.mockImplementation((_scope, action) => (action.kind === "snapshot" ? Promise.resolve(snapshot) : reply()) as never);
const accept = () => answers(() => Promise.resolve({ kind: "accepted", request: "a", turn: "b" }));
const sent = () => send.mock.calls.filter(([, action]) => action.kind !== "snapshot");
const session = (tasks: TaskItem[], openChatTask?: (task: number) => void) =>
  ({ props: { openChatTask }, catalog: () => ({ tasks }) }) as unknown as WorkerSession;
type View = ReturnType<typeof render>;
async function write(view: View, text: string) {
  fireEvent.input(await view.findByRole("textbox"), { target: { value: text } });
  flush();
  const button = view.getByRole<HTMLButtonElement>("button", { name: "Send" });
  await waitFor(() => expect(button.disabled).toBe(false));
  fireEvent.click(button);
}
const task = {
  id: 2,
  title: "Ship",
  revision: 3,
  status: "needs_you",
  note: "The build passed.",
  decision: {
    revision: 3,
    question: "When?",
    choices: ["Today", "Tomorrow"],
    recommended: "Tomorrow",
    confirm: false,
  },
} satisfies TaskItem;
afterEach(() => {
  cleanup();
  send.mockReset();
  localStorage.clear();
});

it("sends one answer across rapid clicks and shows stale replies", async () => {
  send.mockRejectedValue("already answered");
  const view = render(() => <OwnerQuestion scope={scope} task={task} />);
  const button = view.getByRole("button", { name: /Tomorrow.*Recommended/ });
  fireEvent.click(button);
  fireEvent.click(button);
  expect(send).toHaveBeenCalledTimes(1);
  expect(send).toHaveBeenCalledWith(scope, {
    kind: "answerTask",
    task: 2,
    revision: 3,
    text: "Tomorrow",
    close: false,
  });
  await waitFor(() =>
    expect(view.getByRole("alert").textContent).toContain("already answered"),
  );
});
it("takes a choice that the host settles without a turn", async () => {
  answers(() => Promise.resolve({ kind: "changed", change: {} }));
  const view = render(() => <OwnerQuestion scope={scope} task={task} />);
  fireEvent.click(view.getByRole("button", { name: "Today" }));
  expect(await view.findByText("You · Today")).toBeTruthy();
  expect(view.queryByRole("alert")).toBeNull();
});
it("keeps revision feedback distinct from closing", async () => {
  accept();
  const result = {
    ...task,
    decision: {
      ...task.decision,
      confirm: true,
      choices: ["Yes, close it", "Needs changes"],
    },
  };
  const view = render(() => <OwnerQuestion scope={scope} task={result} />);
  fireEvent.click(view.getByText("Needs changes"));
  flush();
  expect(sent()).toHaveLength(0);
  await write(view, "Check mobile");
  await waitFor(() => expect(sent()).toEqual([[scope, expect.objectContaining({ text: "Check mobile", close: false })]]));
});
it("lists the recommended choice first and Other last, which opens a focused field", async () => {
  accept();
  const view = render(() => <OwnerQuestion scope={scope} task={task} />);
  const labels = () => view.getAllByRole("button").map((b) => b.textContent);
  expect(labels()).toEqual(["TomorrowRecommended", "Today", "Other"]);
  expect(view.queryByRole("textbox")).toBeNull();
  fireEvent.click(view.getByText("Other"));
  flush();
  await waitFor(() => expect(document.activeElement).toBe(view.getByRole("textbox")));
  expect(sent()).toHaveLength(0);
  fireEvent.click(view.getByText("Back"));
  flush();
  await waitFor(() => expect(document.activeElement?.textContent).toContain("Tomorrow"));
  fireEvent.click(view.getByText("Other"));
  flush();
  await write(view, "Next week");
  await waitFor(() => expect(sent()).toEqual([[scope, expect.objectContaining({ text: "Next week", close: false })]]));
});
it("never recommends closing by its place and asks a missing fact directly", async () => {
  accept();
  const confirm = { ...task, decision: { ...task.decision, confirm: true, recommended: undefined, choices: ["Yes, close it", "Needs changes"] } };
  const view = render(() => <OwnerQuestion scope={scope} task={confirm} />);
  expect(view.getAllByRole("button").map((b) => b.textContent)).toEqual(["Yes, close it", "Needs changes", "Other"]);
  view.unmount();
  const fact = { ...task, decision: { ...task.decision, choices: [], recommended: undefined } };
  const open = render(() => <OwnerQuestion scope={scope} task={fact} />);
  expect(await open.findByRole("textbox")).toBeTruthy();
  expect(open.queryByText("Other")).toBeNull();
  expect(open.queryByText("Back")).toBeNull();
});
it("starts the recommended next step and stops only on the last choice", () => {
  send.mockResolvedValue({ kind: "accepted", request: "a", turn: "b" });
  const next = {
    ...task,
    decision: {
      ...task.decision,
      next: 1,
      recommended: "Start with the P1 fixes",
      choices: ["Start with the P1 fixes", "Test phones", "Close without follow-up"],
    },
  };
  for (const [label, text, close] of [
    ["Start with the P1 fixes", "Start with the P1 fixes", false],
    ["Close without follow-up", "", true],
  ] as const) {
    const view = render(() => <OwnerQuestion scope={scope} task={next} />);
    expect(view.getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Start with the P1 fixesRecommended",
      "Test phones",
      "Close without follow-up",
      "Other",
    ]);
    fireEvent.click(view.getByText(label));
    expect(send).toHaveBeenLastCalledWith(scope, expect.objectContaining({ text, close }));
    view.unmount();
  }
});
it("keeps what each button does when the recommended choice moves first", () => {
  accept();
  const confirm = { ...task, decision: { ...task.decision, confirm: true, recommended: "Needs changes", choices: ["Yes, close it", "Needs changes"] } };
  const view = render(() => <OwnerQuestion scope={scope} task={confirm} />);
  expect(view.getAllByRole("button")[0].textContent).toBe("Needs changesRecommended");
  fireEvent.click(view.getByText("Needs changes"));
  flush();
  expect(sent()).toHaveLength(0);
  fireEvent.click(view.getByText("Back"));
  flush();
  fireEvent.click(view.getByText("Yes, close it"));
  expect(send).toHaveBeenCalledWith(scope, expect.objectContaining({ text: "", close: true }));
});
it("projects answered and replaced asks and keeps off-page open questions reachable", () => {
  const ask = record(1, "");
  ask.source = "tool";
  ask.item = {
    kind: "effectEnded",
    operation: "ask_owner",
    success: true,
    receipt: JSON.stringify({ task: 2, revision: 1, question: "First?" }),
  };
  const answer = record(2, "");
  answer.request = "answer/2/1";
  answer.turn = "next";
  answer.item = {
    kind: "user",
    text: "Task #2\nQuestion: First?\nMy answer: Tomorrow",
    fingerprint: "x",
  };
  const history = rows([ask, answer]);
  expect(history[0].ask?.answer).toBe("Tomorrow");
  const view = render(() => {
    const q = ownerQuestions(
      scope,
      () => session([task, { ...task, id: 3 }]),
      () => history,
      () => undefined,
      () => false,
    );
    return (
      <>
        <q.Jump />
        <q.At row={history[0]} />
        <q.Earlier />
      </>
    );
  });
  expect(view.getByText("Needs you · 2")).toBeTruthy();
  expect(view.getAllByText("When?")).toHaveLength(2);
  expect(view.getByText("First? · Tomorrow")).toBeTruthy();
});
it("names an open question in one line that opens its task", () => {
  const open = vi.fn();
  const view = render(() => {
    const q = ownerQuestions(scope, () => session([task], open), () => [], () => undefined, () => false);
    return <q.Earlier />;
  });
  expect(view.getByRole("group", { name: "Needs you" }).textContent).toBe("Needs youWhen?Open");
  fireEvent.click(view.getByRole("button", { name: /^Open / }));
  expect(open).toHaveBeenCalledWith(2);
  expect(send).not.toHaveBeenCalled();
});
