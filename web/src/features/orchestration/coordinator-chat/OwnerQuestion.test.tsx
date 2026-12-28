import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { OwnerQuestion, ownerQuestions } from "./OwnerQuestion";
import { chatRequest } from "./chatRequest";
import { record } from "./fixtures";
import { rows } from "./history";
import type { TaskItem } from "../workerSessionModel";

vi.mock("./chatRequest", () => ({ chatRequest: vi.fn() }));
const send = vi.mocked(chatRequest);
const scope = { spaceId: "work", activationEpoch: 7 };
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
it("keeps revision feedback distinct from closing", () => {
  send.mockResolvedValue({ kind: "accepted", request: "a", turn: "b" });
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
  expect(send).not.toHaveBeenCalled();
  fireEvent.input(view.getByRole("textbox"), {
    target: { value: "Check mobile" },
  });
  flush();
  fireEvent.click(view.getByText("Send"));
  expect(send).toHaveBeenCalledWith(
    scope,
    expect.objectContaining({ text: "Check mobile", close: false }),
  );
});
it("projects answered and replaced asks and keeps off-page open questions reachable", () => {
  const ask = record(1, "");
  ask.source = "tool";
  ask.item = {
    kind: "effectEnded",
    operation: "task_update",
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
      () => [task, { ...task, id: 3 }],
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
