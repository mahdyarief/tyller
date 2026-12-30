import * as clipboard from "@/core/textClipboard";
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { WorkerSession } from "../WorkerPanel";
import type { TaskItem } from "../workerSessionModel";
import { AnswerDrafts } from "./AnswerDrafts";
import { chatRequest } from "./chatRequest";
import { drafts, taskDraft } from "./draftStorage";
import { OwnerQuestion, ownerQuestions } from "./OwnerQuestion";
import type { QuestionRow } from "./questionRows";

vi.mock("./chatRequest", () => ({ chatRequest: vi.fn() }));
const send = vi.mocked(chatRequest);
const scope = { spaceId: "work", activationEpoch: 7 };
const format = {
  id: "format",
  revision: 2,
  question: "Which formats?",
  detail: "One file per format.",
  choices: ["PDF", "CSV"],
  recommended: "CSV",
  multiple: true,
  allowText: false,
};
const name = {
  id: "name",
  revision: 2,
  question: "File name?",
  choices: [],
  multiple: false,
  allowText: true,
};
function item(
  questions: QuestionRow[] = [format, name],
  revision = 2,
): TaskItem {
  return {
    id: 1,
    title: "Export",
    createdAt: 5,
    status: "needs_you",
    revision,
    note: "Choose settings",
    decision: {
      revision: 2,
      question: "How should we export?",
      choices: [],
      confirm: false,
      questions,
    },
  };
}
afterEach(() => {
  cleanup();
  send.mockReset();
  vi.restoreAllMocks();
  localStorage.clear();
});

it("shows two decisions without accepting a recommendation or Enter in the text field", () => {
  const view = render(() => <OwnerQuestion scope={scope} task={item()} />);
  expect(view.getByText("2 questions left")).toBeTruthy();
  expect(view.getByText(format.detail)).toBeTruthy();
  expect(
    view
      .getByRole("button", { name: /CSV.*Recommended/ })
      .getAttribute("aria-pressed"),
  ).toBe("false");
  const text = view.getByRole("textbox");
  fireEvent.input(text, { target: { value: "Totals" } });
  fireEvent.keyDown(text, { key: "Enter" });
  flush();
  expect(send).not.toHaveBeenCalled();
});

it("keeps the other answer field, its focus and draft when a second device replies", async () => {
  const [task, update] = createSignal(item());
  send.mockResolvedValue({
    kind: "accepted",
    request: "answer/1/2",
    turn: "turn",
  });
  const view = render(() => <OwnerQuestion scope={scope} task={task()} />);
  const field = view.getByRole<HTMLInputElement>("textbox");
  field.focus();
  fireEvent.input(field, { target: { value: "Ledger" } });
  flush();
  update(item([{ ...format, answer: { selected: ["CSV"] } }, name], 3));
  flush();
  expect(view.getByText("1 question left")).toBeTruthy();
  expect(view.queryByText(format.question)).toBeNull();
  expect(view.getByRole("textbox")).toBe(field);
  expect(document.activeElement).toBe(field);
  expect(field.value).toBe("Ledger");
  const button = view.getByRole("button", {
    name: "Send answer to File name?",
  });
  fireEvent.click(button);
  fireEvent.click(button);
  expect(send).toHaveBeenCalledExactlyOnceWith(scope, {
    kind: "answerTask",
    task: 1,
    revision: 3,
    text: "",
    close: false,
    part: { id: "name", revision: 2, text: "Ledger", selected: [] },
  });
  await view.findByText("Answer saved");
});

it("keeps multiple choices through remount, locks both surfaces and uses one partial receipt", async () => {
  let finish = () => {};
  send.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = () => resolve({ kind: "changed" } as never);
      }),
  );
  const view = render(() => <OwnerQuestion scope={scope} task={item()} />);
  fireEvent.click(view.getByRole("button", { name: "PDF" }));
  flush();
  fireEvent.click(view.getByRole("button", { name: /CSV/ }));
  flush();
  view.unmount();
  const second = render(() => (
    <>
      <OwnerQuestion scope={scope} task={item()} />
      <OwnerQuestion scope={scope} task={item()} />
    </>
  ));
  const buttons = second.getAllByRole<HTMLButtonElement>("button", {
    name: "Send answer to Which formats?",
  });
  for (const button of buttons) fireEvent.click(button);
  flush();
  expect(buttons.every((b) => b.disabled)).toBe(true);
  expect(send).toHaveBeenCalledExactlyOnceWith(scope, {
    kind: "answerTask",
    task: 1,
    revision: 2,
    text: "",
    close: false,
    part: { id: "format", revision: 2, selected: ["PDF", "CSV"] },
  });
  finish();
  await waitFor(() => expect(second.getByText("Answer saved")).toBeTruthy());
});

it("only the current single choice is sent, and stale or denied results never auto-retry", async () => {
  const one = { ...format, multiple: false, allowText: true };
  const view = render(() => <OwnerQuestion scope={scope} task={item([one])} />);
  send.mockRejectedValue("stale_context");
  fireEvent.click(view.getByRole("button", { name: /CSV/ }));
  flush();
  fireEvent.click(view.getByRole("button", { name: "PDF" }));
  flush();
  fireEvent.click(view.getByRole("button", { name: /Send answer/ }));
  await view.findByText(/Question changed/);
  expect(send).toHaveBeenCalledExactlyOnceWith(
    scope,
    expect.objectContaining({
      part: { id: "format", revision: 2, selected: ["PDF"] },
    }),
  );
  send.mockRejectedValue("not granted");
  fireEvent.click(view.getByRole("button", { name: "Other" }));
  flush();
  const answer = view.getByRole("textbox");
  expect(answer.classList).toContain("text-xs");
  expect(answer.classList).toContain("min-h-11");
  fireEvent.input(answer, { target: { value: "Print" } });
  flush();
  fireEvent.click(view.getByRole("button", { name: /Send answer/ }));
  await view.findByText(/need permission/);
  expect(send).toHaveBeenLastCalledWith(
    scope,
    expect.objectContaining({
      part: { id: "format", revision: 2, selected: [], text: "Print" },
    }),
  );
  expect(send).toHaveBeenCalledTimes(2);
});

it("keeps an earlier row available for copy only, scoped to the task and activation", () => {
  const [task, update] = createSignal(item());
  const [epoch, activate] = createSignal(7);
  const target = () => ({ ...scope, activationEpoch: epoch() });
  const view = render(() => (
    <>
      <AnswerDrafts scope={target()} task={task()} />
      <OwnerQuestion scope={target()} task={task()} />
    </>
  ));
  fireEvent.input(view.getByRole("textbox"), { target: { value: "Prior" } });
  flush();
  expect(view.queryByText(/Earlier answer/)).toBeNull();
  update(item([{ ...name, revision: 3, question: "Folder?" }, format], 3));
  flush();
  expect(view.getByRole<HTMLInputElement>("textbox").value).toBe("");
  expect(view.getByText(/Earlier answer/)).toBeTruthy();
  activate(8);
  flush();
  expect(view.queryByText(/Earlier answer/)).toBeNull();
  activate(7);
  flush();
  fireEvent.click(view.getByRole("button", { name: "Discard draft" }));
  flush();
  expect(view.queryByText(/Earlier answer/)).toBeNull();
  expect(send).not.toHaveBeenCalled();
});

it("filters pending groups by chat ownership and counts the rows on a single card", () => {
  const tasks = [item(), { ...item(), id: 2, title: "Other task" }];
  const openChatTask = vi.fn();
  const session = {
    props: { openChatTask },
    catalog: () => ({ tasks }),
  } as unknown as WorkerSession;
  const view = render(() => {
    const { Jump, Earlier } = ownerQuestions(
      scope,
      () => session,
      () => [],
      () => undefined,
      () => false,
      (id) => id === 1,
    );
    return (
      <>
        <Jump />
        <Earlier />
      </>
    );
  });
  expect(view.container.querySelectorAll("[data-owner-question]")).toHaveLength(
    1,
  );
  fireEvent.click(view.getByRole("button", { name: "Needs you · 2" }));
  expect(openChatTask).toHaveBeenCalledExactlyOnceWith(1);
});

it("does not store sensitive answers and disables invalid or restricted submissions", () => {
  const [restricted, restrict] = createSignal(false);
  const view = render(() => (
    <OwnerQuestion scope={scope} task={item([name])} disabled={restricted()} />
  ));
  const submit = view.getByRole<HTMLButtonElement>("button", {
    name: /Send answer/,
  });
  fireEvent.input(view.getByRole("textbox"), {
    target: { value: "é".repeat(1025) },
  });
  flush();
  expect(submit.disabled).toBe(true);
  fireEvent.input(view.getByRole("textbox"), {
    target: { value: "password=fixture" },
  });
  flush();
  expect(JSON.stringify(localStorage)).not.toContain("fixture");
  restrict(true);
  flush();
  expect(submit.disabled).toBe(true);
  fireEvent.click(submit);
  expect(send).not.toHaveBeenCalled();
});

it("does not let a stale editor act on a replacement or a different Space", () => {
  const [task, update] = createSignal(item());
  const [space, switchTo] = createSignal("work");
  const view = render(() => (
    <OwnerQuestion
      scope={{ spaceId: space(), activationEpoch: 7 }}
      task={task()}
    />
  ));
  fireEvent.click(view.getByRole("button", { name: "PDF" }));
  flush();
  const submit = view.getByRole("button", { name: /Send answer to Which/ });
  update(item([{ ...format, revision: 4, question: "New formats?" }, name], 4));
  flush();
  fireEvent.click(submit);
  expect(
    view.getByRole<HTMLButtonElement>("button", { name: /Send answer to New/ })
      .disabled,
  ).toBe(true);
  switchTo("other");
  update(item());
  flush();
  expect(
    view.getByRole<HTMLButtonElement>("button", {
      name: /Send answer to Which/,
    }).disabled,
  ).toBe(true);
  expect(send).not.toHaveBeenCalled();
});

it("keeps the draft when the host refuses the new action and offers no flat fallback", async () => {
  send.mockRejectedValue("invalid_request");
  const view = render(() => <OwnerQuestion task={item()} scope={scope} />);
  fireEvent.click(view.getByRole("button", { name: "PDF" }));
  flush();
  fireEvent.click(view.getByRole("button", { name: /Send answer to Which/ }));
  await view.findByText(/Update Tyller/);
  expect(send).toHaveBeenCalledOnce();
  expect(
    view.getByRole("button", { name: /PDF/ }).getAttribute("aria-pressed"),
  ).toBe("true");
});

it("carries a draft across handoff but requires a new decision after an engine change", async () => {
  const [chatId, move] = createSignal("base");
  const [generation, change] = createSignal(2);
  const target = () => ({
    ...scope,
    chatId: chatId(),
    generation: generation(),
  });
  const view = render(() => (
    <OwnerQuestion scope={target()} task={item([name])} />
  ));
  const field = () => view.getByRole<HTMLInputElement>("textbox");
  const submit = () =>
    view.getByRole<HTMLButtonElement>("button", { name: /Send answer/ });
  fireEvent.input(field(), { target: { value: "Ledger" } });
  flush();
  const old = submit();
  move("destination");
  flush();
  expect(field().value).toBe("Ledger");
  fireEvent.click(old);
  expect(send).not.toHaveBeenCalled();
  change(3);
  flush();
  expect(view.queryByDisplayValue("Ledger")).toBeNull();
  expect(view.getByRole("button", { name: "Copy draft" })).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Discard draft" }));
  flush();
  expect(field().value).toBe("");
  expect(submit().disabled).toBe(true);
  send.mockResolvedValue({
    kind: "accepted",
    request: "answer/1/2",
    turn: "done",
  });
  fireEvent.input(field(), { target: { value: "Fresh" } });
  flush();
  fireEvent.click(submit());
  await waitFor(() =>
    expect(send).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ chatId: "destination" }),
      expect.objectContaining({
        part: {
          id: "name",
          revision: 2,
          generation: 3,
          selected: [],
          text: "Fresh",
        },
      }),
    ),
  );
});

function earlierDraft(revision: string, value = "Private reply") {
  const about = taskDraft(`answer/1/${revision}`, 5);
  const slot = drafts(false).slot(scope, about);
  slot.save(value);
  return () => drafts(false).slot(scope, about).initial;
}

it("labels a single draft by task and revision, keeping its original copy and discard target", () => {
  const copy = vi
    .spyOn(clipboard, "writeClipboardText")
    .mockResolvedValue(undefined);
  const read = earlierDraft("1");
  const view = render(() => <AnswerDrafts scope={scope} task={item()} />);
  expect(
    view.getByText("Earlier answer draft · Task #1 · Revision 1"),
  ).toBeTruthy();
  expect(view.queryByText("Private reply")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Copy draft" }));
  expect(copy).toHaveBeenCalledExactlyOnceWith("Private reply");
  expect(read()).toBe("Private reply");
  fireEvent.click(view.getByRole("button", { name: "Discard draft" }));
  flush();
  expect(read()).toBe("");
  expect(send).not.toHaveBeenCalled();
});

it("uses the saved row key only for an unambiguous question in the same group revision", () => {
  const copy = vi
    .spyOn(clipboard, "writeClipboardText")
    .mockResolvedValue(undefined);
  const raw = JSON.stringify({ text: "Q4", selected: [], other: true });
  const read = earlierDraft("2/name", raw);
  const done = { ...name, answer: { selected: [], text: "Q3" } };
  const [task, change] = createSignal(item([done], 9));
  const view = render(() => <AnswerDrafts scope={scope} task={task()} />);
  expect(
    view.getByText("Earlier answer draft · Task #1 · Revision 2 · File name?"),
  ).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Copy draft" }));
  expect(copy).toHaveBeenCalledExactlyOnceWith("Q4");
  const origin = task().decision;
  if (!origin) throw Error("Expected group");
  for (const decision of [
    { ...origin, revision: 3, questions: [done] },
    { ...origin, questions: [{ ...done, revision: 3 }] },
    { ...origin, questions: [done, done] },
    undefined,
  ]) {
    change({ ...item(), decision });
    flush();
    expect(
      view.getByText(
        "Earlier answer draft · Task #1 · Revision 2 · Group draft 1",
      ),
    ).toBeTruthy();
    expect(view.container.textContent).not.toMatch(/2\/name|File name|Q4/);
    expect(read()).toBe(raw);
  }
});

it("distinguishes unavailable group drafts without showing row IDs or discarding a sibling", () => {
  const a = earlierDraft("1/where");
  const b = earlierDraft("1/when", "Second");
  const view = render(() => (
    <AnswerDrafts scope={scope} task={{ ...item(), decision: undefined }} />
  ));
  expect(view.getByText(/Revision 1 · Group draft 1/)).toBeTruthy();
  expect(view.getByText(/Revision 1 · Group draft 2/)).toBeTruthy();
  expect(view.container.textContent).not.toMatch(/where|when|Second/);
  fireEvent.click(view.getAllByRole("button", { name: "Discard draft" })[1]);
  flush();
  expect(a()).toBe("Private reply");
  expect(b()).toBe("");
  expect(view.getAllByRole("button", { name: "Copy draft" })).toHaveLength(1);
});
