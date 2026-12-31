// @vitest-environment jsdom
import type { ChatRequest, WorkNotice } from "@/core/commands";
import { WorkRow } from "@/features/header/WorkRow";
import fixture from "@/features/orchestration/tests/fixtures/work.json";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

const send = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: send } }));
vi.mock("@/core/commands", () => ({ commands: { coordinatorChat: send } }));
afterEach(() => {
  cleanup();
  send.mockReset();
  localStorage.clear();
});
const scope = { spaceId: "s", activationEpoch: 1 };
const row: WorkNotice = {
  ...scope,
  id: "task:s:1",
  spaceName: "Space",
  task: 1,
  revision: 3,
  title: "Release",
  note: "Check first",
  label: "Needs your answer",
  group: "needs",
  kind: "attention",
  at: 1,
  read: false,
  agent: null,
  provider: null,
  leafId: null,
  question: fixture.planQuestion,
};
const answers = () =>
  send.mock.calls.filter(([r]) => r.action.kind === "answerTask");
async function open(initial = row) {
  send.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "snapshot")
      return {
        kind: "snapshot",
        access: { ready: true, choiceRevision: 4, rights: {} },
        snapshot: {
          available: true,
          canAssign: true,
          readOnly: false,
          change: { generation: 1 },
        },
      };
    return { ...fixture.answerReceipt, turn: "one" };
  });
  const [current, update] = createSignal(initial);
  render(() => (
    <WorkRow
      row={current()}
      pending={false}
      onAcknowledge={vi.fn()}
      onOpen={vi.fn()}
    />
  ));
  fireEvent.click(screen.getByText("Review decision"));
  await screen.findByText(fixture.approval.text);
  return update;
}

/** A choice alone is no answer. */
function choose(text: string) {
  fireEvent.click(screen.getByText(text));
  flush();
  expect(answers()).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: /^Send answer/ }));
}

// jsdom dispatches the key events but does not synthesize a native button click.
function activate(button: HTMLButtonElement, key: "Enter" | " ") {
  button.focus();
  expect(document.activeElement).toBe(button);
  expect(button.type).toBe("button");
  expect(fireEvent.keyDown(button, { key })).toBe(true);
  if (key === "Enter") button.click();
  fireEvent.keyUp(button, { key });
  if (key === " ") button.click();
}

it("shows the pending plan and sends its revision exactly once on activation", async () => {
  await open();
  const option = screen.getByRole<HTMLButtonElement>("button", {
    name: /^Start with this plan/,
  });
  expect(answers()).toHaveLength(0);
  activate(option, "Enter");
  flush();
  expect(answers()).toHaveLength(0);
  const reply = screen.getByRole<HTMLButtonElement>("button", {
    name: /^Send answer/,
  });
  activate(reply, "Enter");
  reply.click();
  flush();
  await screen.findByText(/You · Start with this plan/);
  expect(answers()).toEqual([[{ ...scope, action: fixture.approval }]]);
});
it("opens the plan and waits for requested changes before answering", async () => {
  await open();
  activate(
    screen.getByRole<HTMLButtonElement>("button", { name: "Change the plan" }),
    " ",
  );
  flush();
  await vi.dynamicImportSettled();
  expect(answers()).toHaveLength(0);
  for (const text of ["Export CSV", "Open file", "All rows present", "Export"])
    expect(screen.getByText(text)).toBeTruthy();
  const input = await screen.findByRole("textbox", {
    name: "Requested changes",
  });
  fireEvent.input(input, { target: { value: "Wait for QA" } });
  flush();
  const button = screen.getByRole<HTMLButtonElement>("button", {
    name: "Send",
  });
  await waitFor(() => expect(button.disabled).toBe(false));
  button.click();
  await screen.findByText(/You · Wait for QA/);
  expect(answers()).toEqual([
    [{ ...scope, action: { ...fixture.answer, text: "Wait for QA" } }],
  ]);
});
it("drops the old option on a question change and leaves identical labels ordinary", async () => {
  const update = await open();
  const old = screen.getByText(fixture.approval.text);
  const { question, choices, confirm, revision } = fixture.planQuestion;
  update({
    ...row,
    revision: 4,
    question: { question, choices, confirm, revision: revision + 1 },
  });
  flush();
  fireEvent.click(old);
  expect(answers()).toHaveLength(0);
  expect(screen.queryByText("Plan approval")).toBeNull();
  choose("Change the plan");
  flush();
  expect(answers()).toEqual([
    [
      {
        ...scope,
        action: { ...fixture.answer, revision: 4, text: "Change the plan" },
      },
    ],
  ]);
});

it("never builds an approval from unmarked historical labels", async () => {
  const { question, choices, confirm, revision } = fixture.planQuestion;
  await open({ ...row, question: { question, choices, confirm, revision } });
  expect(screen.queryByText("Plan approval")).toBeNull();
  choose(fixture.approval.text);
  flush();
  await screen.findByText(/You · Start with this plan/);
  expect(answers()).toEqual([
    [{ ...scope, action: { ...fixture.answer, text: fixture.approval.text } }],
  ]);
});
it("lets an owner close a manual confirmation without starting a turn", async () => {
  await open({
    ...row,
    question: {
      question: "Close now?",
      choices: [fixture.approval.text, "Revise"],
      confirm: true,
      revision: 2,
    },
  });
  send.mockResolvedValue({ kind: "changed" });
  choose(fixture.approval.text);
  flush();
  await screen.findByText(/You ·/);
  expect(answers()).toEqual([
    [{ ...scope, action: { ...fixture.answer, text: "", close: true } }],
  ]);
});
