import type { ChatRecord_Serialize } from "@/core/bindings";
import { cleanup, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it } from "vitest";
import type { WorkerSession } from "../WorkerPanel";
import type { TaskItem } from "../workerSessionModel";
import { record } from "./fixtures";
import { HistoryRow } from "./HistoryRow";
import { rows } from "./history";
import { ownerQuestions } from "./OwnerQuestion";
import { tasksForChat } from "./questionRows";

afterEach(cleanup);

// Same bytes as grouped_answers_from_two_devices_commit_once_across_restart.
const raw = `Task #1 ("Export")
Question: "Settings?"
My answer: [format] "Which?" ["CSV", "PDF"]
[name] "File name?" "Ledger"`;
const display =
  "Task #1 · Export\nSettings?\n\nWhich?\n• CSV\n• PDF\n\nFile name?\nLedger";
const decision = {
  revision: 2,
  question: "Settings?",
  choices: [],
  confirm: false,
  answer: "All questions answered",
  questions: [
    {
      id: "format",
      revision: 2,
      question: "Which?",
      choices: ["PDF", "CSV"],
      multiple: true,
      allowText: false,
      answer: { selected: ["CSV", "PDF"] },
    },
    {
      id: "name",
      revision: 2,
      question: "File name?",
      choices: [],
      multiple: false,
      allowText: true,
      answer: { selected: [], text: "Ledger" },
    },
  ],
};
const task: TaskItem = {
  id: 1,
  title: "Export",
  status: "in_progress",
  revision: 4,
  decision,
};
const sent = (text = raw): ChatRecord_Serialize => ({
  ...record(2, ""),
  source: "desktop",
  request: "answer/1/2",
  item: { kind: "user", text, fingerprint: "saved" },
});
function show(message = sent(), initial: TaskItem[] = [task]) {
  const [tasks, set] = createSignal(initial);
  const row = rows([message], tasks)[0];
  const view = render(() => <HistoryRow row={row} />);
  return { row, text: () => view.container.textContent, set };
}

it("renders the saved group without changing original text, and falls back when the task leaves this chat", () => {
  const message = sent();
  const before = JSON.stringify(message);
  const { row, text, set } = show(message);
  expect(text()).toContain(display);
  expect(text()).not.toContain("[format]");
  expect(row.user).toBe(raw);
  expect(JSON.stringify(message)).toBe(before);
  set([]);
  flush();
  expect(text()).toContain(raw);
  expect(text()).not.toContain(display);
});

it("also presents answers beside their original receipt in a read-only chat", () => {
  const receipt: ChatRecord_Serialize = {
    ...record(1, ""),
    turn: "earlier",
    source: "tool",
    item: {
      kind: "effectEnded",
      operation: "ask_owner",
      success: true,
      receipt: JSON.stringify({ task: 1, revision: 2, question: "Settings?" }),
    },
  };
  const history = rows([receipt, sent()], () => [task]);
  const session = {
    catalog: () => ({ tasks: [task] }),
  } as unknown as WorkerSession;
  const view = render(() => {
    const q = ownerQuestions(
      { spaceId: "work", activationEpoch: 5 },
      () => session,
      () => history,
      () => undefined,
      () => true,
    );
    return <q.At row={history[0]} />;
  });
  expect(view.container.textContent).toBe(display);
  expect(view.queryByRole("button")).toBeNull();
  expect(history[0].record).toBe(receipt);
});

it("keeps browser punctuation, combining marks, literal escapes and free-text line breaks", () => {
  const text = 'A, "B"\ne\u0301 👩‍💻 \\u{301}';
  const saved = String.raw`A, \"B\"\ne\u{301} 👩\u{200d}💻 \\u{301}`;
  const copy = structuredClone(task);
  if (copy.decision?.questions?.[1].answer)
    copy.decision.questions[1].answer.text = text;
  const message = { ...sent(raw.replace("Ledger", saved)), source: "browser" };
  expect(show(message, [copy]).text()).toContain(
    display.replace("Ledger", text),
  );
});

it("leaves manual lookalikes, unknown turns, wrong tasks and incomplete or stale answers untouched", () => {
  const partial = structuredClone(task);
  if (partial.decision?.questions) delete partial.decision.questions[1].answer;
  for (const message of [
    { ...sent(), request: "manual" },
    { ...sent(), request: null },
    { ...sent(), request: "answer/2/2" },
    { ...sent(), request: "answer/1/3" },
    { ...sent(), turn: null },
    { ...sent(), source: "tool" },
  ]) {
    expect(show(message).text()).toContain(raw);
  }
  for (const item of [
    partial,
    { ...task, title: "Replaced" },
    { ...task, decision: undefined },
    { ...task, decision: { ...decision, answer: null } },
    { ...task, decision: { ...decision, confirm: true } },
  ]) {
    expect(show(sent(), [item]).text()).toContain(raw);
  }
  const edited = raw.replace("CSV", "XLS");
  expect(show(sent(edited)).text()).toContain(edited);
});

it("never fills a changed receipt or a conversation lacking a task catalog", () => {
  const receipt: ChatRecord_Serialize = {
    ...record(1, ""),
    turn: "earlier",
    source: "tool",
    item: {
      kind: "effectEnded",
      operation: "ask_owner",
      success: true,
      receipt: JSON.stringify({ task: 1, revision: 2, question: "Replaced?" }),
    },
  };
  const history = rows([receipt, sent()], () => [task]);
  expect(history[0].groupAnswer?.()).toBeUndefined();
  expect(rows([sent()])[0].groupAnswer?.()).toBeUndefined();
  expect(rows([sent()])[0].user).toBe(raw);
});

it("does not apply the group label to a single free text answer imitating its body", () => {
  const single = {
    ...task,
    decision: {
      ...decision,
      questions: undefined,
      answer: raw.split("My answer: ")[1],
    },
  };
  expect(show(sent(), [single]).text()).toContain(raw);
});

it("keeps all text when a legacy turn groups multiple user records", () => {
  const extra = { ...sent("Extra"), seq: 3, request: "manual" };
  const merged = rows([sent(), extra], () => [task])[0];
  expect(merged.user).toBe(`${raw}Extra`);
  expect(merged.groupAnswer?.()).toBeUndefined();
});

it("rechecks a historical reply after a handoff or loss of catalog access", () => {
  const session = {
    catalog: () => ({ tasks: [task] }),
  } as unknown as WorkerSession;
  const [access, setAccess] = createSignal<WorkerSession | undefined>(session);
  const [owner, setOwner] = createSignal(1);
  const message = sent();
  const [row] = rows([message], () =>
    tasksForChat(access(), (id) => id === owner()),
  );
  const view = render(() => <HistoryRow row={row} />);
  const check = (text: string) => {
    flush();
    expect(view.container.textContent).toContain(text);
    expect(row.user).toBe(raw);
    expect(row.record).toBe(message);
  };
  check(display);
  setOwner(2);
  check(raw);
  setOwner(1);
  check(display);
  setAccess(undefined);
  check(raw);
  setAccess(session);
  check(display);
});
