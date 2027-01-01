import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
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
  kind: "snapshot",
  access: { ready: true, choiceRevision: 1, rights: {} },
  snapshot: {
    available: true,
    canAssign: true,
    readOnly: false,
    change: { generation: 1 },
  },
} as never;
/** The composer first reads the chat; everything else gets this. */
const answers = (reply: () => Promise<unknown>) =>
  send.mockImplementation(
    (_scope, action) =>
      (action.kind === "snapshot"
        ? Promise.resolve(snapshot)
        : reply()) as never,
  );
const accept = () =>
  send.mockImplementation(async (_, action) => {
    if (action.kind !== "answerTask") return snapshot;
    return { kind: "accepted", request: `answer/${action.task}/3`, turn: "b" };
  });
const sent = () =>
  send.mock.calls.filter(([, action]) => action.kind !== "snapshot");
const session = (tasks: TaskItem[], openChatTask?: (task: number) => void) =>
  ({
    props: { openChatTask },
    catalog: () => ({ tasks }),
  }) as unknown as WorkerSession;
type View = ReturnType<typeof render>;
/** Chooses, then sends: a choice alone is no answer. */
function choose(view: Pick<View, "getByRole">, option: HTMLElement) {
  fireEvent.click(option);
  flush();
  fireEvent.click(view.getByRole("button", { name: /^Send answer/ }));
}
async function write(view: View, text: string) {
  fireEvent.input(await view.findByRole("textbox"), {
    target: { value: text },
  });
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
  const reply = view.getByRole<HTMLButtonElement>("button", {
    name: "Send answer to When?",
  });
  expect(reply.disabled).toBe(true);
  fireEvent.click(view.getByRole("button", { name: "Today" }));
  fireEvent.click(button);
  flush();
  expect(button.getAttribute("aria-pressed")).toBe("true");
  expect(send).not.toHaveBeenCalled();
  reply.focus();
  fireEvent.click(reply);
  fireEvent.click(reply);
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
  // The choice stays, and the same button sends it again.
  expect(document.activeElement).toBe(reply);
  expect(button.getAttribute("aria-pressed")).toBe("true");
});
it("takes a choice that the host settles without a turn", async () => {
  answers(() => Promise.resolve({ kind: "changed", change: {} }));
  const view = render(() => <OwnerQuestion scope={scope} task={task} />);
  choose(view, view.getByRole("button", { name: "Today" }));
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
  await waitFor(() =>
    expect(sent()).toEqual([
      [scope, expect.objectContaining({ text: "Check mobile", close: false })],
    ]),
  );
});
it("lists the recommended choice first and Other last, which opens a focused field", async () => {
  accept();
  const view = render(() => <OwnerQuestion scope={scope} task={task} />);
  const labels = () => view.getAllByRole("button").map((b) => b.textContent);
  expect(labels()).toEqual(["Tomorrow Recommended", "Today", "Other", "Send answer"]);
  expect(view.getByText("Recommended").classList.contains("basis-full")).toBe(
    false,
  );
  expect(view.queryByRole("textbox")).toBeNull();
  fireEvent.click(view.getByText("Other"));
  flush();
  await waitFor(() =>
    expect(document.activeElement).toBe(view.getByRole("textbox")),
  );
  expect(sent()).toHaveLength(0);
  fireEvent.click(view.getByText("Back"));
  flush();
  await waitFor(() =>
    expect(document.activeElement?.textContent).toContain("Tomorrow"),
  );
  fireEvent.click(view.getByText("Other"));
  flush();
  await write(view, "Next week");
  await waitFor(() =>
    expect(sent()).toEqual([
      [scope, expect.objectContaining({ text: "Next week", close: false })],
    ]),
  );
});
it("never recommends closing by its place and asks a missing fact directly", async () => {
  accept();
  const confirm = {
    ...task,
    decision: {
      ...task.decision,
      confirm: true,
      recommended: undefined,
      choices: ["Yes, close it", "Needs changes"],
    },
  };
  const view = render(() => <OwnerQuestion scope={scope} task={confirm} />);
  expect(view.getAllByRole("button").map((b) => b.textContent)).toEqual([
    "Yes, close it",
    "Needs changes",
    "Other",
    "Send answer",
  ]);
  view.unmount();
  const fact = {
    ...task,
    decision: { ...task.decision, choices: [], recommended: undefined },
  };
  const open = render(() => <OwnerQuestion scope={scope} task={fact} />);
  expect(await open.findByRole("textbox")).toBeTruthy();
  expect(open.queryByText("Other")).toBeNull();
  expect(open.queryByText("Back")).toBeNull();
});
it("starts the recommended next step and stops only on the last choice", async () => {
  answers(() => Promise.resolve({ kind: "changed", change: {} }));
  const next = {
    ...task,
    decision: {
      ...task.decision,
      next: 1,
      recommended: "Start with the P1 fixes",
      choices: [
        "Start with the P1 fixes",
        "Test phones",
        "Close without follow-up",
      ],
    },
  };
  for (const [label, text, close] of [
    ["Start with the P1 fixes", "Start with the P1 fixes", false],
    ["Close without follow-up", "", true],
  ] as const) {
    const view = render(() => <OwnerQuestion scope={scope} task={next} />);
    expect(view.getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Start with the P1 fixes Recommended",
      "Test phones",
      "Close without follow-up",
      "Other",
      "Send answer",
    ]);
    choose(view, view.getByText(label));
    expect(send).toHaveBeenLastCalledWith(
      scope,
      expect.objectContaining({ text, close }),
    );
    await view.findByText(`You · ${label}`);
    view.unmount();
  }
});
it("keeps what each button does when the recommended choice moves first", () => {
  accept();
  const confirm = {
    ...task,
    decision: {
      ...task.decision,
      confirm: true,
      recommended: "Needs changes",
      choices: ["Yes, close it", "Needs changes"],
    },
  };
  const view = render(() => <OwnerQuestion scope={scope} task={confirm} />);
  expect(view.getAllByRole("button")[0].textContent).toBe(
    "Needs changes Recommended",
  );
  fireEvent.click(view.getByText("Needs changes"));
  flush();
  expect(sent()).toHaveLength(0);
  fireEvent.click(view.getByText("Back"));
  flush();
  choose(view, view.getByText("Yes, close it"));
  expect(send).toHaveBeenCalledWith(
    scope,
    expect.objectContaining({ text: "", close: true }),
  );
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
    const q = ownerQuestions(
      scope,
      () => session([task], open),
      () => [],
      () => undefined,
      () => false,
    );
    return <q.Earlier />;
  });
  expect(view.getByRole("group", { name: "Needs you" }).textContent).toBe(
    "Needs you#2 ShipWhen?2 options · 1 recommendedReview decision",
  );
  fireEvent.click(view.getByRole("button", { name: "Review decision" }));
  fireEvent.click(view.getByRole("button", { name: "Open task #2 Ship" }));
  expect(open.mock.calls).toEqual([[2], [2]]);
  expect(send).not.toHaveBeenCalled();
});

const jump = (
  tasks: () => TaskItem[],
  open?: (task: number) => void,
  log?: HTMLElement,
) =>
  render(() => {
    const live = {
      props: { openChatTask: open },
      catalog: () => ({ tasks: tasks() }),
    } as unknown as WorkerSession;
    const q = ownerQuestions(
      scope,
      () => live,
      () => [],
      () => log,
      () => false,
    );
    return <q.Jump />;
  });
it("shows no chip when nothing asks the owner", () => {
  const answered = { ...task, decision: { ...task.decision, answer: "Today" } };
  const view = jump(
    () => [answered, { ...task, id: 4, status: "in_progress" }],
    vi.fn(),
  );
  expect(view.queryByRole("button")).toBeNull();
});
it("opens the only task that asks with one click", () => {
  const open = vi.fn();
  const view = jump(
    () => [task, { ...task, id: 4, status: "in_progress" }],
    open,
  );
  const chip = view.getByRole("button", { name: "Needs you · 1" });
  expect(chip.getAttribute("aria-haspopup")).toBeNull();
  fireEvent.click(chip);
  expect(open.mock.calls).toEqual([[2]]);
});
it("lists several, the longest wait first, and goes straight to the last one left", async () => {
  const open = vi.fn();
  const [tasks, update] = createSignal<TaskItem[]>([
    { ...task, id: 2, title: "New", updatedAt: 30 },
    { ...task, id: 3, title: "Old", updatedAt: 10 },
    { ...task, id: 4, title: "Busy", status: "in_progress", updatedAt: 1 },
  ]);
  const view = jump(tasks, open);
  fireEvent.click(view.getByRole("button", { name: "Needs you · 2" }));
  const items = await screen.findAllByRole("menuitem");
  expect(items.map((item) => item.textContent)).toEqual(["#3Old", "#2New"]);
  expect(open).not.toHaveBeenCalled();
  fireEvent.click(items[0]);
  expect(open.mock.calls).toEqual([[3]]);
  update((all) => all.filter((item) => item.id !== 3));
  flush();
  fireEvent.click(view.getByRole("button", { name: "Needs you · 1" }));
  expect(open.mock.calls).toEqual([[3], [2]]);
});
it("goes to the question in the chat where tasks cannot be opened", () => {
  const log = document.createElement("div");
  log.innerHTML = '<section data-owner-question="2" tabindex="-1"></section>';
  document.body.append(log);
  const view = jump(() => [task], undefined, log);
  fireEvent.click(view.getByRole("button", { name: "Needs you · 1" }));
  expect(document.activeElement).toBe(log.firstElementChild);
  log.remove();
});
it("goes to the next open question of the list after an answer, and to none after the last", async () => {
  accept();
  const view = render(() => (
    <div role="list">
      {[1, 2, 3].map((id) => (
        <OwnerQuestion inline scope={scope} task={{ ...task, id }} />
      ))}
    </div>
  ));
  const question = (id: number) =>
    view.container.querySelector<HTMLElement>(`[data-owner-question="${id}"]`);
  const answer = (id: number) =>
    choose(within(question(id)!), question(id)!.querySelector("button")!);
  answer(2);
  await waitFor(() => expect(document.activeElement).toBe(question(3)));
  expect(question(2)).toBeNull();
  answer(3);
  await waitFor(() => expect(document.activeElement).toBe(question(1)));
  answer(1);
  await waitFor(() => expect(question(1)).toBeNull());
  expect(document.activeElement).toBe(document.body);
});

it("puts the decision and impact before an expandable plan and keeps long choices intact while sending", async () => {
  const choice =
    "Include archived records and preserve the full history in a separate CSV export";
  const question = "Include archived lists?";
  const goal = "Export all lists with their history";
  const item = {
    ...task,
    note: goal,
    doneMeans: "All rows present",
    plan: { goal, approved: false, parts: [], verify: "Count exported rows" },
    decision: {
      ...task.decision,
      question,
      choices: ["Active only", choice],
      recommended: choice,
    },
  };
  let finish: () => void = () => {};
  answers(
    () =>
      new Promise((resolve) => {
        finish = () => resolve({ kind: "changed" });
      }),
  );
  const view = render(() => <OwnerQuestion task={item} scope={scope} />);
  const plan = view.getByText("View plan and checks").closest("details");
  expect(plan?.open).toBe(false);
  expect(view.getByText("Count exported rows").closest("details")).toBe(plan);
  expect(view.getByText(goal).closest("details")).toBeNull();
  expect(view.container.textContent).toContain(question + goal);
  const answer = view.getByRole<HTMLButtonElement>("button", {
    name: `${choice} Recommended`,
  });
  expect(answer.querySelector(".flex-wrap")).toBeTruthy();
  expect(view.getByText("Recommended").classList.contains("basis-full")).toBe(
    true,
  );
  choose(view, answer);
  flush();
  expect(view.getByRole("status").textContent).toBe("Sending answer…");
  expect(answer.disabled).toBe(true);
  finish();
  expect(await view.findByText(`You · ${choice}`)).toBeTruthy();
});
