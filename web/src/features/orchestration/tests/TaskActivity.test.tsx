import type { ChatReply_Serialize, TaskEntry_Serialize as Entry } from "@/core/bindings";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { chatRequest } from "../coordinator-chat/chatRequest";
import TaskActivity from "../TaskActivity";
import type { TaskItem, WorkerSession } from "../WorkerPanel";

vi.mock("../coordinator-chat/chatRequest", () => ({ chatRequest: vi.fn() }));
const request = vi.mocked(chatRequest);
beforeEach(() => { request.mockReset(); });
afterEach(cleanup);

const scope = { spaceId: "s", activationEpoch: 1 };
const session = { scope, props: {} } as unknown as WorkerSession;
const entry = (id: number, more: Partial<Entry>): Entry =>
  ({ id, at: 1000 * id, by: "agent", kind: "note", ...more });
const reply = (entries: Entry[], earlier = false) =>
  ({ kind: "activity", activity: { task: 1, entries, earlier } }) as ChatReply_Serialize;
const task = (activity: number): TaskItem => ({ id: 1, title: "Export", status: "waiting", revision: 1, activity });
const rows = () => screen.getAllByRole("listitem").map((row) => row.textContent);

function show(first = task(1)) {
  const [item, update] = createSignal(first);
  render(() => <TaskActivity task={item()} session={session} now={60_000} />);
  return (next: TaskItem) => { update(next); flush(); };
}

it("shows the newest entries with who did what, and the rest on demand", async () => {
  request.mockResolvedValue(reply([
    ...[-6, -5, -4, -3, -2, -1, 0].map((id) => entry(id, { text: `Step ${id}` })),
    entry(1, { kind: "created" }),
    entry(2, { kind: "worker", by: "tyller", worker: "oak" }),
    entry(3, { kind: "report", by: "tyller", worker: "oak", outcome: "done", text: "CSV works" }),
    entry(4, { kind: "question", text: "Which one?" }),
    entry(5, { kind: "answer", by: "person", text: "CSV" }),
    entry(6, { kind: "status", status: "done", outcome: "checked", text: "Ships" }),
  ]));
  show();
  await waitFor(() => expect(rows()).toHaveLength(10));
  expect(rows().at(-3)).toContain("Coordinator asked you");
  expect(rows().at(-2)).toContain("You answered");
  expect(rows().at(-1)).toContain("Coordinator checked the result and closed it");
  fireEvent.click(screen.getByRole("button", { name: "Show 3 earlier" }));
  flush();
  expect(rows()).toHaveLength(13);
  expect(rows()[8]).toContain("oak started");
  expect(rows()[9]).toContain("oak reported done");
  expect(screen.queryByText(/not kept/)).toBeNull();
});

it("says a note once when a change of the state only carries it along", async () => {
  request.mockResolvedValue(reply([
    entry(1, { kind: "status", by: "tyller", status: "needs_you", text: "The work stopped." }),
    entry(2, { kind: "status", by: "person", status: "canceled", text: "The work stopped." }),
  ]));
  show();
  await waitFor(() => expect(rows()).toHaveLength(2));
  expect(screen.getAllByText("The work stopped.")).toHaveLength(1);
  expect(rows()[1]).toContain("You moved it to Canceled");
});

it("does not say started for a start that failed, and says why", async () => {
  request.mockResolvedValue(reply([
    entry(1, { kind: "worker", by: "tyller", worker: "oak", outcome: "failed", text: "This agent is not installed." }),
  ]));
  show();
  await waitFor(() => expect(rows()).toHaveLength(1));
  expect(rows()[0]).toContain("oak could not start");
  expect(rows()[0]).toContain("This agent is not installed.");
});

it("reads again only when the task has a newer entry, and drops a late answer", async () => {
  let late!: (value: ChatReply_Serialize) => void;
  request.mockReturnValueOnce(new Promise((resolve) => { late = resolve; }));
  request.mockResolvedValueOnce(reply([entry(2, { text: "Newer" })], true));
  const update = show();
  update({ ...task(1), revision: 2 });
  expect(request).toHaveBeenCalledTimes(1);
  update(task(2));
  await screen.findByText("Newer");
  late(reply([entry(1, { text: "Older" })]));
  await Promise.resolve();
  flush();
  expect(screen.queryByText("Older")).toBeNull();
  expect(screen.getByText("Earlier activity was not kept.")).toBeTruthy();
});

it("offers another try when it cannot be read", async () => {
  request.mockRejectedValueOnce("not granted").mockResolvedValueOnce(reply([entry(1, { kind: "created" })]));
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
  await waitFor(() => expect(rows()).toHaveLength(1));
  expect(screen.queryByRole("alert")).toBeNull();
});

it("shows what a worker was told", async () => {
  request.mockResolvedValue(reply([
    entry(1, { kind: "note", by: "agent", worker: "oak", text: "Use CSV" }),
  ]));
  show();
  await waitFor(() => expect(rows()).toHaveLength(1));
  expect(rows()[0]).toContain("wrote to oak");
  expect(rows()[0]).toContain("Use CSV");
});

it("shows a comment, why it has no reply, and the reply as formatted text", async () => {
  request.mockResolvedValue(reply([
    entry(1, { kind: "comment", by: "person", text: "Use CSV", images: 2, key: "a" }),
    entry(2, { kind: "comment", by: "person", text: "And JSON", outcome: "failed", key: "b" }),
    entry(3, { kind: "reply", text: "**Done** for CSV", key: "a" }),
  ]));
  show();
  await waitFor(() => expect(rows()).toHaveLength(3));
  expect(rows()[0]).toContain("You commented");
  expect(rows()[0]).toContain("2 images, in the chat");
  expect(rows()[0]).toContain("Waiting for the Coordinator…");
  expect(rows()[1]).toContain("The Coordinator could not reply.");
  await waitFor(() => expect(screen.getByText("Done").tagName).toBe("STRONG"));
});

it("matches only the recorded personal answers to saved question rows", async () => {
  const cols = '[cols] "Which columns?" ["Date", "Name, ref."]';
  const where = '[where] "Where?" "C:\\\\QA \\"cafe\\u{301}\\" 👩\\u{200d}💻"';
  const old = '[where] "Where?" "Archive"';
  const answer = (id: number, text: string) =>
    entry(id, { kind: "answer", by: "person", text });
  const history = [
    answer(1, cols),
    answer(2, where),
    answer(3, old),
    entry(4, { kind: "comment", by: "person", text: cols }),
    entry(5, { kind: "answer", text: cols }),
    { ...answer(6, cols), outcome: "changes_requested" },
    answer(7, '[where] "Where?" "\\u{ffffff}"'),
  ];
  request.mockResolvedValue(reply(history));
  const destination = 'C:\\QA "cafe\u0301" 👩‍💻';
  const update = show({
    ...task(1),
    decision: {
      revision: 1,
      question: "Export",
      choices: [],
      confirm: false,
      questions: [
        {
          id: "where",
          revision: 1,
          question: "Where?",
          choices: [],
          multiple: false,
          allowText: true,
          answer: { selected: [], text: destination },
        },
        {
          id: "cols",
          revision: 1,
          question: "Which columns?",
          choices: ["Name, ref.", "Date"],
          multiple: true,
          allowText: false,
          answer: { selected: ["Date", "Name, ref."] },
        },
      ],
    },
  });
  await waitFor(() => expect(rows()).toHaveLength(7));
  expect(rows()[0]).toContain("Which columns?\n• Date\n• Name, ref.");
  expect(rows()[1]).toContain(`Where?\n${destination}`);
  expect(rows()[2]).toContain(old);
  for (const index of [3, 4, 5]) expect(rows()[index]).toContain(cols);
  expect(rows()[6]).toContain("\\u{ffffff}");
  expect(history[0].text).toBe(cols);
  expect(history[1].text).toBe(where);
  update(task(1));
  expect(rows()[0]).toContain(cols);
  expect(rows()[1]).toContain(where);
  expect(request).toHaveBeenCalledOnce();
});
