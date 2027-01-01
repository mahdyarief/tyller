import type { ChatItem_Serialize, ChatRecord_Serialize } from "@/core/bindings";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, For, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { pendingReply } from "../tests/fixtures/coordinator";
import type { WorkerSession } from "../WorkerPanel";
import { record } from "./fixtures";
import { HistoryRow } from "./HistoryRow";
import { latest, prepend, rows } from "./history";

afterEach(cleanup);
function event(
  seq: number,
  item: ChatItem_Serialize,
  turn: string | null = "t",
): ChatRecord_Serialize {
  return { ...record(seq, ""), timestampMs: Date.now(), item, turn };
}
function turn(
  seq: number,
  state: Extract<ChatItem_Serialize, { kind: "turn" }>["state"],
  reason: string | null = null,
) {
  return event(seq, { kind: "turn", state, reason });
}
function report(
  seq: number,
  summary: string,
  run = "",
  task: string | null = "9",
) {
  return event(seq, { kind: "worker", summary, run, task }, null);
}
function mount(initial: ChatRecord_Serialize[], session?: WorkerSession) {
  const [records, set] = createSignal(initial);
  render(() => (
    <For each={rows(records())} keyed={(r) => r.seq}>
      {(row) => (
        <HistoryRow
          agents={pendingReply.access.agents}
          row={row()}
          session={session}
        />
      )}
    </For>
  ));
  return (next: ChatRecord_Serialize[]) => {
    set(next);
    flush();
  };
}

it("keeps one message through queue, streaming, replacement and completion", async () => {
  const start = [
    event(1, { kind: "user", text: "Help", fingerprint: "private" }),
    turn(2, "queued"),
  ];
  const update = mount(start, {
    runs: () => [{ status: "running", title: "Other work" }],
  } as unknown as WorkerSession);
  expect(screen.getByRole("status").parentElement?.textContent).toContain(
    "Help",
  );
  const first = screen.getByRole("article");
  expect(screen.getByRole("status").textContent).toContain("Queued");
  const running = [
    ...start,
    turn(3, "running"),
    event(4, { kind: "effectStarted", operation: "codex_turn" }),
  ];
  update(running);
  expect(screen.getByRole("status").textContent).toContain("Working…");
  const streaming = [...running, record(5, "Hello", true)];
  update(streaming);
  expect(screen.getByRole("status").textContent).toContain("Working…");
  expect(screen.getByText("Hello")).toBeTruthy();
  update([...running, record(5, "Hello world"), turn(6, "completed")]);
  expect(screen.getByRole("article")).toBe(first);
  expect(screen.getByText("Help")).toBeTruthy();
  expect(screen.getByText("Hello world")).toBeTruthy();
  expect(first.textContent).not.toMatch(/Done|Turn ·|codex_turn|private/);
  expect(screen.queryByText("Technical details")).toBeNull();
});

it("wraps long unbroken paths in replies and inline code", () => {
  const path = "/home/dy/" + "nested".repeat(90);
  mount([record(1, "Folder: `" + path + "`"), turn(2, "completed")]);
  const text = screen.getByText(path);
  expect(text.tagName).toBe("CODE");
  expect(text.textContent).toContain(path);
  expect(text.className).toContain("[overflow-wrap:anywhere]");
  expect(text.closest("p")?.className).toContain("min-w-0");
});

it("reassembles only the latest cumulative batch across pages", () => {
  const chunk = (seq: number, text: string, batch: number) =>
    event(seq, {
      kind: "assistant",
      text,
      partial: false,
      truncated: false,
      batch,
    });
  const older = {
    records: [chunk(1, "stale", 1), chunk(2, "ab", 2)],
    nextBefore: null,
  };
  const tail = { records: [chunk(3, "cd", 2)], nextBefore: 3 };
  const all = prepend(tail, older, 3);
  expect(rows(all.records)[0].answer?.join("")).toBe("abcd");
  expect(
    rows(
      latest(all, { ...tail, records: [chunk(3, "ef", 3)] }).records,
    )[0].answer?.join(""),
  ).toBe("ef");
});

it("labels each reply and handles interleaved turns", () => {
  mount([
    turn(1, "running"),
    { ...turn(2, "queued"), turn: "second" },
    record(3, "First"),
    { ...record(4, "Second"), turn: "second" },
    { ...record(5, "Third"), turn: "third", engine: "claude", model: "secret" },
  ]);
  expect(screen.getAllByText("Codex")).toHaveLength(2);
  expect(screen.getByText("Claude Code")).toBeTruthy();
  expect(screen.queryByText(/secret/)).toBeNull();
  expect(screen.queryByRole("status")).toBeNull();
});

it("distinguishes incompatible commands from a CLI startup failure", () => {
  const update = mount([turn(1, "failed", "engine_tool_mismatch")]);
  expect(screen.getByRole("alert").textContent).toContain("matching versions");
  update([turn(1, "failed", "engine_launch_failed")]);
  expect(screen.getByRole("alert").textContent).toContain(
    "CLI runs in a terminal",
  );
});

it("keeps recovery next to the failed reply and retains it on a later turn", () => {
  const failure = [turn(1, "failed", "login_required")];
  const update = mount(failure);
  expect(screen.getByRole("alert").textContent).toContain("Sign in to Codex");
  update([...failure, { ...turn(2, "uncertain"), turn: "next" }]);
  expect(screen.getByText(/Sign in/).closest("details")).toBeNull();
  expect(screen.getByText("Earlier reply failed")).toBeTruthy();
  expect(
    screen.getByText("This reply stopped before it finished."),
  ).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.queryByRole("button")).toBeNull();
});

it("updates one task through approval, running, question and a retry without stale links", async () => {
  const focus = vi.fn();
  const openChatTask = vi.fn();
  const [reason, change] = createSignal("approval");
  const [run, setRun] = createSignal("one");
  const session = {
    props: { openChatTask },
    focus,
    catalog: () => ({
      tasks: [{ id: 9, title: "Export", reason: reason(), runs: [run()] }],
    }),
    runs: () => [
      { runId: "one", status: "running", tabId: 81, provider: "claude" },
    ],
  } as unknown as WorkerSession;
  const initial = [report(1, "Export · planned")];
  const update = mount(initial, session);
  const first = screen.getByRole("article");
  expect(screen.getByText(/Waiting for approval/)).toBeTruthy();
  change("");
  flush();
  expect(screen.getByText("Claude Code · Task #9")).toBeTruthy();
  expect(screen.getByText("Running")).toBeTruthy();
  change("question");
  update([...initial, report(2, "helper · question · Which file?", "one")]);
  expect(screen.getByText("Question")).toBeTruthy();
  expect(screen.getByText("Which file?")).toBeTruthy();
  fireEvent.click(screen.getByText("Open task"));
  fireEvent.click(screen.getByRole("button", { name: /^More:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Open tab" }));
  expect(focus).toHaveBeenCalledWith(81);
  expect(openChatTask).toHaveBeenCalledWith(9);
  change("");
  setRun("two");
  update([
    ...initial,
    report(2, "helper · question · Which file?", "one"),
    report(3, "helper · failed · Disk full", "two"),
  ]);
  expect(screen.getByRole("article")).toBe(first);
  expect(screen.queryByRole("button", { name: /^More:/ })).toBeNull();
  expect(focus).toHaveBeenCalledTimes(1);
  expect(screen.getByText("Failed")).toBeTruthy();
  expect(screen.getByText("Disk full").closest("details")).toBeNull();
  expect(screen.queryByText("Which file?")).toBeNull();
});

it("retains offline report text across exit and task updates without inventing links", () => {
  mount([
    report(
      1,
      "helper · done · Exported · 4 files\nAll checked",
      "private-run",
      null,
    ),
    report(2, "helper · exited", "private-run"),
    report(3, "CSV · export · done"),
  ]);
  const card = screen.getByRole("article");
  expect(card.textContent).toContain("CSV · export");
  expect(card.textContent).toContain("Worker report");
  expect(card.textContent).toContain("Exported · 4 files\nAll checked");
  // A finished report is a detail, a failure or a question is not.
  expect(screen.getByText("Worker report").closest("details")?.open).toBe(false);
  expect(card.textContent).not.toContain("private-run");
  expect(screen.getByText("Terminal closed")).toBeTruthy();
  expect(screen.getByText("Finished")).toBeTruthy();
  expect(
    screen.queryByRole("button", { name: /Open tab|Open task|More:/ }),
  ).toBeNull();
});

it("puts the checked result on the task card, apart from what the worker claimed", () => {
  const [task, setTask] = createSignal({
    id: 9,
    title: "Export",
    status: "waiting",
    note: "Reported",
    runs: ["one"],
  });
  const session = {
    props: {},
    catalog: () => ({ tasks: [task()] }),
    runs: () => [],
  } as unknown as WorkerSession;
  mount([report(1, "helper · done · Exported", "one")], session);
  const card = screen.getByRole("article");
  expect(card.querySelector("[data-task-result]")).toBeNull();
  setTask({
    ...task(),
    status: "done",
    note: "4 files written, checksums match. Not checked: Windows",
  });
  flush();
  expect(card.querySelector("[data-task-result]")?.textContent).toContain(
    "Not checked: Windows",
  );
  expect(card.textContent).toContain("Exported");
});

it("shows a closed task as one line with its result and links", () => {
  mount([
    event(
      1,
      {
        kind: "closed",
        task: 9,
        revision: 4,
        title: "Export",
        result: "4 files. Not checked: Windows",
        links: ["https://github.com/o/r/pull/12"],
        verdict: null,
        followUp: null,
      },
      null,
    ),
  ]);
  expect(screen.getByRole("article").textContent).toBe(
    "Closed · Task #9 Export · 4 files. Not checked: Windows · https://github.com/o/r/pull/12",
  );
});

it("folds routine steps but keeps approvals and failed operations visible", () => {
  mount([
    event(1, { kind: "effectStarted", operation: "assign" }),
    event(2, { kind: "effectEnded", operation: "assign", success: false }),
    turn(3, "awaitingApproval"),
  ]);
  expect(screen.getByText("1 step").closest("details")?.open).toBe(false);
  expect(
    screen
      .getByText("Waiting for approval from the Space owner")
      .closest("details"),
  ).toBeNull();
  expect(screen.getByText(/Failed · assign/).closest("details")).toBeNull();
});

it("folds repeated tools in sequence without counting the engine", () => {
  const read = {
    kind: "tool",
    name: "task_list",
    allowed: true,
    summary: "",
  } as const;
  mount([
    turn(1, "queued"),
    turn(2, "running"),
    event(3, { kind: "effectStarted", operation: "openclaude_turn" }),
    event(4, read),
    event(5, read),
    event(6, { kind: "effectStarted", operation: "task_create" }),
    event(7, { kind: "effectEnded", operation: "task_create", success: true }),
    event(8, { kind: "effectStarted", operation: "agent_spawn" }),
    event(9, { kind: "effectEnded", operation: "agent_spawn", success: true }),
    turn(10, "completed"),
  ]);
  const details = screen.getByText("4 steps").closest("details");
  if (!details) throw new Error("Missing disclosure");
  expect(details.open).toBe(false);
  details.open = true;
  fireEvent(details, new Event("toggle"));
  flush();
  expect(details.textContent).toContain(
    "Read tasks ×2› Created task› Started worker",
  );
  expect(details.textContent).not.toMatch(/Turn ·|openclaude_turn|task_list/);
});

it.each(["failed", "uncertain"] as const)(
  "keeps %s diagnostics without a second error",
  (state) => {
    mount([
      event(1, {
        kind: "effectEnded",
        operation: "openclaude_turn",
        success: false,
      }),
      turn(2, state, "effect_uncertain"),
    ]);
    expect(screen.queryByText(/Failed ·/)).toBeNull();
    const details = screen.getByText("Technical details").closest("details");
    if (!details) throw new Error("Missing disclosure");
    details.open = true;
    fireEvent(details, new Event("toggle"));
    flush();
    expect(details.textContent).toContain(`${state} · effect_uncertain`);
  },
);

it("overrides a stale running report after restart", () => {
  mount([report(1, "Worker · running", "lost")], {
    props: {},
    runs: () => [],
    catalog: () => ({
      tasks: [
        {
          id: 9,
          status: "waiting",
          setBy: "tyller",
          runs: ["lost"],
          note: "Tyller restarted, result unknown",
        },
      ],
    }),
  } as unknown as WorkerSession);
  expect(screen.getByText("Needs check")).toBeTruthy();
  expect(screen.queryByText("Running")).toBeNull();
});

it("counts one direct action and keeps its failure visible", () => {
  const tool = { kind: "tool", name: "file_read" } as const;
  mount([
    event(1, {
      ...tool,
      allowed: false,
      summary: "Awaiting approval · Read plan",
    }),
    event(2, { ...tool, allowed: true, summary: "Starting · Read plan" }),
    event(3, { ...tool, allowed: false, summary: "Failed · Read plan" }),
    turn(4, "failed"),
  ]);
  expect(screen.getByText("1 step")).toBeTruthy();
  expect(screen.getByText("Failed · Read plan").closest("details")).toBeNull();
});

it("starts a new activity clock and paragraph when a reply continues", () => {
  const [row] = rows([
    { ...turn(1, "running"), timestampMs: 50 },
    record(2, "Checking files.", true),
    turn(3, "uncertain", "interrupted"),
    { ...turn(4, "running", "continuing"), timestampMs: 15000 },
    record(5, "All tests passed."),
  ]);
  expect(row.started).toBe(15000);
  expect(row.answer?.join("")).toBe("Checking files.\n\nAll tests passed.");
});

it("shows a comment without its frame and links it to the task", () => {
  const openChatTask = vi.fn();
  const said = event(1, {
    kind: "user",
    text: 'Task #9 ("Export")\nComment: Use CSV\nplease',
    fingerprint: "x",
  });
  said.request = "comment/9/a";
  mount([said], {
    props: { openChatTask },
    runs: () => [],
    catalog: () => ({ tasks: [{ id: 9, title: "Export" }] }),
  } as unknown as WorkerSession);
  expect(
    screen.getByText(
      (_, node) =>
        node?.textContent === "Use CSV\nplease" && !node.children.length,
    ),
  ).toBeTruthy();
  fireEvent.click(
    screen.getByRole("button", { name: "Comment on task #9 · Export" }),
  );
  expect(openChatTask).toHaveBeenCalledWith(9);
});

it("shows the result and failed checks ahead of a routine report in Coordinator", () => {
  const task = {
    id: 9,
    title: "CSV",
    status: "done",
    runs: ["one"],
    note: "Windows not checked",
    summary: { done: "Export ready", passed: 2, total: 3 },
    testOutcome: "failed",
    testPolicy: "investigation",
  };
  const session = {
    props: {},
    catalog: () => ({ tasks: [task] }),
    runs: () => [
      { runId: "one", status: "complete", tabName: "fir", provider: "local" },
    ],
  } as unknown as WorkerSession;
  mount([report(1, "helper · done · Changed three files", "one")], session);
  const card = screen.getByRole("article");
  expect(screen.getByText("Export ready").closest("details")).toBeNull();
  expect(screen.getByText("Windows not checked")).toBeTruthy();
  expect(card.querySelector("[data-task-meta]")?.textContent).toContain(
    "fir · local",
  );
  expect(card.querySelector("[data-task-evidence]")?.textContent).toContain(
    "Failed (2/3)",
  );
  expect(screen.getByText("Changed three files").closest("details")?.open).toBe(
    false,
  );
});
