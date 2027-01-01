import { writeClipboardText } from "@/core/textClipboard";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { WorkerSession } from "../WorkerPanel";
import { QueueHint } from "./Activity";
import { ChatMarkdown } from "./ChatMarkdown";
import { TaskCard } from "./Events";
import { record } from "./fixtures";
import { HistoryRow } from "./HistoryRow";
import { rows } from "./history";

vi.mock("@/core/textClipboard", () => ({
  writeClipboardText: vi.fn(async () => {}),
}));
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

it("renders safe Markdown and copies the original report", async () => {
  vi.useFakeTimers();
  const text = [
    "## Result",
    "**checked** and *ready* and `path`",
    "",
    "- oak",
    "- pine",
    "",
    "1. first",
    "",
    "|A|B|",
    "|---|---|",
    "|1|2|",
    "",
    "> note",
    "",
    "[site](https://example.org) [bad](javascript:alert(1)) ![hidden](https://example.org/a.png)",
    "<script>alert(1)</script><img src=x onerror=alert()>",
  ].join("\n");
  const { container } = render(() => <ChatMarkdown text={text} />);
  for (const tag of [
    "h2",
    "strong",
    "em",
    "code",
    "ul",
    "ol",
    "table",
    "blockquote",
    "a[href]",
  ])
    expect(container.querySelector(tag), tag).toBeTruthy();
  expect(
    container.querySelector("script,img,[onerror],a[href^='javascript:']"),
  ).toBeNull();
  const button = screen.getByRole("button", { name: "Copy report" });
  const icon = button.innerHTML;
  expect(button.textContent).toBe("");
  fireEvent.click(button);
  expect(writeClipboardText).toHaveBeenCalledWith(text);
  await vi.advanceTimersByTimeAsync(0);
  flush();
  expect(screen.getByRole("button", { name: "Copied" })).toBe(button);
  expect(button.innerHTML).not.toBe(icon);
  await vi.advanceTimersByTimeAsync(1500);
  flush();
  expect(button.title).toBe("Copy report");
  expect(button.innerHTML).toBe(icon);
});

it("shows a warning icon when copying a report fails", async () => {
  vi.mocked(writeClipboardText).mockRejectedValueOnce(new Error("denied"));
  render(() => <ChatMarkdown text="Report" />);
  const button = screen.getByRole("button", { name: "Copy report" });
  const icon = button.innerHTML;
  fireEvent.click(button);
  expect(await screen.findByRole("button", { name: "Copy failed" })).toBe(
    button,
  );
  expect(button.title).toBe("Copy failed");
  expect(button.innerHTML).not.toBe(icon);
});

it("keeps an unfinished fence scrollable inside a phone column", () => {
  const [text, set] = createSignal("| heading |\n|--");
  const { container } = render(() => (
    <div style={{ width: "390px" }}>
      <ChatMarkdown text={text()} />
    </div>
  ));
  set("```js\n" + "x".repeat(800));
  flush();
  const pre = container.querySelector("pre");
  expect(pre?.textContent).toContain("x".repeat(800));
  expect(pre?.closest('[class*="overflow-x-auto"]')).toBeTruthy();
  fireEvent.click(screen.getByText("Expand report"));
  flush();
  expect(screen.getByText("Collapse report")).toBeTruthy();
});

it("shows one phase while streaming and offers switching after silence", () => {
  vi.useFakeTimers();
  const started = Date.now();
  const [phase, set] = createSignal("thinking");
  const switchAgent = vi.fn();
  render(() => (
    <HistoryRow
      switchAgent={switchAgent}
      activity={phase()}
      row={{
        record: record(1, ""),
        seq: 1,
        events: [],
        state: "running",
        started,
        answer: ["Checking"],
      }}
    />
  ));
  expect(screen.getByRole("status").textContent).toContain("Thinking");
  set("tool");
  flush();
  expect(screen.getByRole("status").textContent).toContain("Using a tool");
  vi.advanceTimersByTime(21000);
  flush();
  expect(screen.getByRole("status").textContent).toMatch(
    /No recent update.*21s/,
  );
  fireEvent.click(screen.getByText("Switch agent"));
  expect(switchAgent).toHaveBeenCalledOnce();
});

it.each([
  ["starting", "Starting"],
  ["running", "Running"],
  ["waiting_paste", "Needs attention"],
  ["manual", "Needs attention"],
  ["question", "Question"],
  ["failed", "Failed"],
  ["complete", "Finished"],
  ["exit", "Worker exited without a report"],
  ["person", "Stopped"],
])("shows worker state %s without re-sending", (status, label) => {
  const compose = vi.fn();
  const focus = vi.fn();
  const ended = ["exit", "person"].includes(status);
  const session = {
    props: {},
    catalog: () => ({
      ended: ended ? [{ runId: "a", by: status, reported: false }] : [],
    }),
    runs: () =>
      ended
        ? []
        : [
            {
              runId: "a",
              tabId: 1,
              status,
              canSend: true,
              wait: { reason: "trust" },
              startedAt: Date.now() - 5000,
            },
          ],
    focus,
  } as unknown as WorkerSession;
  const worker = { kind: "worker", run: "a", task: "1", summary: "" } as const;
  const { container } = render(() => (
    <TaskCard
      session={session}
      compose={compose}
      row={{ worker, seq: 1, record: record(1, ""), events: [] }}
    />
  ));
  expect(container.textContent).toContain(label);
  if (status === "waiting_paste") {
    expect(container.textContent).toContain("Possible trust prompt");
    fireEvent.click(screen.getByText("Open tab"));
    expect(focus).toHaveBeenCalledWith(1);
  }
  if (status === "exit" || status === "failed") {
    expect(compose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Ask Coordinator again"));
    expect(compose).toHaveBeenCalledOnce();
  }
});

it("tells in chat that a report is unreviewed and leaves the action to the task card", () => {
  const [reviewing, set] = createSignal(true);
  const openChatTask = vi.fn();
  const session = {
    props: { openChatTask }, runs: () => [],
    catalog: () => ({ tasks: [{ id: 1, title: "Oak", status: "waiting", revision: 1, runs: ["a"] }] }),
  } as unknown as WorkerSession;
  const worker = { kind: "worker", run: "a", task: "1", summary: "" } as const;
  render(() => (
    <TaskCard session={session} review={{ seq: 8, task: 1, paused: true, waiting: false, reason: null, reviewing: reviewing() }}
      row={{ worker, seq: 1, record: record(1, ""), events: [], report: "**Oak**" }} />
  ));
  expect(screen.getByText("Coordinator reviewing…")).toBeTruthy();
  set(false);
  flush();
  expect(screen.getByText(/Three automatic reviews left it open/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Coordinator/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Open task" }));
  expect(openChatTask).toHaveBeenCalledWith(1);
});

it.each([
  [{ waiting: true, reason: null }, "Coordinator reviews it next."],
  [{ waiting: false, reason: "Hourly limit reached" }, "Not reviewed yet. Hourly limit reached."],
  [{ waiting: false, reason: null }, "Not reviewed yet."],
])("says in chat what happens to a report", (state, text) => {
  const worker = { kind: "worker", run: "a", task: "1", summary: "" } as const;
  render(() => (
    <TaskCard review={{ seq: 8, task: 1, paused: false, reviewing: false, ...state }}
      row={{ worker, seq: 1, record: record(1, ""), events: [] }} />
  ));
  expect(screen.getByText(text)).toBeTruthy();
});

it("shows the person's words on the task without replacing the worker report", () => {
  const events = ["Oak · done · Two files changed", "Owner message\ncommit · done · push"]
    .map((summary, i) => ({ ...record(i + 1, ""), turn: null, item: { kind: "worker", run: "a", task: "1", summary } as const }));
  const [row] = rows(events);
  expect(row).toMatchObject({ status: "done", report: "Two files changed", asked: "commit · done · push" });
  render(() => <TaskCard row={row} />);
  expect(screen.getByText("commit · done · push").textContent).toBe("You: commit · done · push");
  const next = { ...events[0], seq: 3, item: { ...events[0].item, run: "b" } };
  expect(rows([...events, next])[0].asked).toBeUndefined();
});

it("uses only host-confirmed silence and clears the banner on resumed output", () => {
  const now = Date.now();
  const [quietSince, output] = createSignal<number>();
  const focus = vi.fn();
  const session = {
    props: { openChatTask: vi.fn() },
    catalog: () => ({ tasks: [{id: 1, runs: ["a"], status: "in_progress"}] }),
    focus,
    runs: () => [{
      runId: "a", status: "running", startedAt: now - 600000,
      updatedAt: now - 600000, quietSince: quietSince(), tabId: 7,
    }],
  } as unknown as WorkerSession;
  const worker = { kind: "worker", run: "a", task: "1", summary: "" } as const;
  render(() => <TaskCard session={session} row={{ worker, seq: 1, record: record(1, ""), events: [] }} />);
  expect(screen.getByText("Running")).toBeTruthy();
  output(now - 120000);
  flush();
  expect(screen.getByText("Needs check")).toBeTruthy();
  expect(screen.getByText("No terminal output for 2 min. Check the terminal for a prompt.")).toBeTruthy();
  expect(screen.queryByText("Open task")).toBeNull();
  fireEvent.click(screen.getByText("Open tab"));
  expect(focus).toHaveBeenCalledWith(7);
  output(undefined);
  flush();
  expect(screen.getByText("Running")).toBeTruthy();
  expect(screen.queryByText(/No terminal output/)).toBeNull();
  expect(screen.getByText("Open task")).toBeTruthy();
});

it("keeps Open task in the meta line of a finished task", () => {
  const session = {
    props: { openChatTask: vi.fn() }, runs: () => [],
    catalog: () => ({tasks: [{ id: 1, title: "Study", status: "done" }]}),
  } as unknown as WorkerSession;
  const worker = { kind: "worker", run: "", task: "1", summary: "" } as const;
  render(() => <TaskCard session={session} row={{ worker, seq: 1, record: record(1, ""), events: [] }} />);
  expect(screen.getByText("Open task").parentElement).toBe(screen.getByText("Task #1").closest(".agents-task-lines"));
});

it("keeps the chat task card compact hooks on coarse and phone layouts", () => {
  const session = {
    props: { openChatTask: vi.fn() },
    catalog: () => ({ tasks: [{ id: 1, title: "Study", status: "in_progress", runs: ["a"], phases: [{ name: "execute", done: false, now: true }], testPolicy: "must_pass" }] }),
    runs: () => [{ runId: "a", status: "running", tabId: 5, tabName: "studio-rest", provider: "codex" }],
  } as unknown as WorkerSession;
  const worker = { kind: "worker", run: "a", task: "1", summary: "" } as const;
  const { container } = render(() => <TaskCard session={session} row={{ worker, seq: 1, record: record(1, ""), events: [] }} />);
  const card = container.querySelector("section.agents-task-card");
  expect(card?.hasAttribute("data-chat-task-card")).toBe(true);
  const more = screen.getByRole("button", { name: /^More: Study/ });
  expect(more.className).not.toContain("max-sm:size-11");
  expect(more.className).not.toContain("pointer-coarse:size-11");
  const step = screen.getByRole("button", { name: "Open task" });
  expect(step.hasAttribute("data-step")).toBe(true);
  expect(step.className).toContain("h-6");
});

it("shares one clock across visible live cards and releases the last subscription", () => {
  vi.useFakeTimers();
  const [visible, show] = createSignal(true);
  const [status, change] = createSignal("running");
  const start = Date.now() - 110_000;
  const session = {
    props: {},
    catalog: () => ({}),
    runs: () => [{ runId: "a", status: status(), startedAt: start }],
  } as unknown as WorkerSession;
  const worker = { kind: "worker", run: "a", task: "1", summary: "" } as const;
  const before = vi.getTimerCount();
  const view = render(() => <>{Array.from({ length: 6 }, (_, seq) =>
    <TaskCard visible={visible()} session={session} row={{ worker, seq, record: record(seq, ""), events: [] }} />
  )}</>);
  flush();
  expect(vi.getTimerCount()).toBe(before + 1);
  vi.advanceTimersByTime(10_000);
  flush();
  expect(screen.getAllByText(/2 min/)).toHaveLength(6);
  show(false);
  flush();
  expect(vi.getTimerCount()).toBe(before);
  show(true);
  flush();
  change("failed");
  flush();
  expect(vi.getTimerCount()).toBe(before);
  change("running");
  flush();
  view.unmount();
  expect(vi.getTimerCount()).toBe(before);
});

it("keeps a known tool visible and resets silence on same-tool heartbeats", () => {
  vi.useFakeTimers();
  const started = Date.now();
  const [last, setLast] = createSignal(started);
  render(() => (
    <>
      <HistoryRow
        activity="tool:task_list"
        activityAt={last()}
        row={{ record: record(1, ""), seq: 1, events: [], state: "running", started }}
      />
      <QueueHint busy={false} queue last={last()} />
    </>
  ));
  vi.advanceTimersByTime(59000);
  flush();
  expect(screen.getByRole("status").textContent).toContain("Read tasks…");
  setLast(Date.now());
  flush();
  vi.advanceTimersByTime(59999);
  flush();
  expect(screen.getByText("Type to queue")).toBeTruthy();
  vi.advanceTimersByTime(1);
  flush();
  expect(screen.getByText("No response for 60s")).toBeTruthy();
  setLast(Date.now());
  flush();
  expect(screen.queryByText("No response for 60s")).toBeNull();
});
