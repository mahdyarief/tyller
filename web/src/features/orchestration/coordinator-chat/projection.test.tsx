import { pendingReply } from "../tests/fixtures/coordinator";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush, For } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { ChatItem_Serialize, ChatRecord_Serialize } from "@/core/bindings";
import type { WorkerSession } from "../WorkerPanel";
import { HistoryRow } from "./HistoryRow";
import { record } from "./fixtures";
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
      {(row) => <HistoryRow agents={pendingReply.access.agents} row={row()} session={session} />}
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
  expect(screen.getByRole("status").parentElement?.textContent).toContain("Help");
  const first = screen.getByRole("article");
  expect(screen.getByRole("status").textContent).toContain(
    "Queued",
  );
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
  expect(screen.getByRole("alert").textContent).toContain("CLI runs in a terminal");
});

it("keeps recovery next to the failed reply and retains it on a later turn", () => {
  const failure = [turn(1, "failed", "login_required")];
  const update = mount(failure);
  expect(screen.getByRole("alert").textContent).toContain("Sign in to Codex");
  update([...failure, { ...turn(2, "uncertain"), turn: "next" }]);
  expect(screen.getByText(/Sign in/).closest("details")).toBeNull();
  expect(screen.getByText("Earlier reply failed")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toContain("Check history");
  expect(screen.queryByRole("button")).toBeNull();
});

it("updates one task through approval, running, question and a retry without stale links", () => {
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
  expect(screen.getByText("Claude Code")).toBeTruthy();
  expect(screen.getByText("Running")).toBeTruthy();
  change("question");
  update([...initial, report(2, "helper · question · Which file?", "one")]);
  expect(screen.getByText("Question")).toBeTruthy();
  expect(screen.getByText("Which file?")).toBeTruthy();
  fireEvent.click(screen.getByText("Open task"));
  const terminal = screen.getByText("Open terminal");
  fireEvent.click(terminal);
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
  expect(screen.queryByText("Open terminal")).toBeNull();
  fireEvent.click(terminal);
  expect(focus).toHaveBeenCalledTimes(1);
  expect(screen.getByText("Failed")).toBeTruthy();
  expect(screen.getByText("Disk full")).toBeTruthy();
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
  expect(card.textContent).not.toContain("private-run");
  expect(screen.getByText("Terminal closed")).toBeTruthy();
  expect(screen.getByText("Done")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Open terminal|Open task/ })).toBeNull();
});

it("folds routine steps but keeps approvals and failed operations visible", () => {
  mount([
    event(1, { kind: "effectStarted", operation: "assign" }),
    event(2, { kind: "effectEnded", operation: "assign", success: false }),
    turn(3, "awaitingApproval"),
  ]);
  expect(screen.getByText("1 step").closest("details")?.open).toBe(false);
  expect(screen.getByText("Waiting for approval").closest("details")).toBeNull();
  expect(screen.getByText(/Failed · assign/).closest("details")).toBeNull();
});
