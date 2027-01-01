import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { TaskItemRow } from "../TaskItemRow";
import type { WorkerSession } from "../WorkerPanel";

vi.mock("@/features/agents", () => ({
  agentSettings: () => undefined,
  enabledAgentProfiles: () => [{ id: "codex", label: "Codex" }],
}));

afterEach(cleanup);

function mount(ids: string[], canOpen = false, conversation = "continues") {
  const [opened, toggle] = createSignal(false);
  const [now, tick] = createSignal(180_000);
  const [space, changeSpace] = createSignal("A");
  const send = vi.fn(async () => ({}));
  const session = {
    worktreeRoot: () => undefined,
    runs: () => [
      {
        runId: "second",
        tabName: "shared",
        provider: "codex",
        status: "running",
        conversation,
        startedAt: 0,
        updatedAt: 120_000,
        report: space() === "A" ? `Long ${"x".repeat(600)}` : "Other Space",
      },
    ],
    catalog: () => ({
      finished:
        space() === "A"
          ? [
              {
                taskId: "first",
                state: "done",
                tabName: "shared",
                report: "First result",
                artifact: "first.md",
              },
              {
                taskId: "unrelated",
                state: "done",
                tabName: "shared",
                report: "Private",
              },
            ]
          : [],
    }),
    busy: () => false,
    confirmStop: () => undefined,
    continuing: () => undefined,
    scope: { spaceId: "A", bootId: "boot", activationEpoch: 1 },
    send,
    onOpenFile: canOpen ? vi.fn() : undefined,
  } as unknown as WorkerSession;
  const view = render(() => (
    <TaskItemRow
      task={{
        id: 1,
        title: "Export",
        revision: 1,
        status: "in_progress",
        runs: ids,
      }}
      session={session}
      now={now}
      opened={opened()}
      onToggleOpened={() => toggle(!opened())}
    />
  ));
  return { view, tick, changeSpace, send };
}

it("shows the latest update on the panel clock and wraps long reports on expansion", () => {
  const { view, tick, changeSpace } = mount(["first", "second"]);
  expect(view.queryByText(/Continued|Updated/)).toBeNull();
  // A report is a detail of the open card.
  expect(view.queryByText(/Long/)).toBeNull();
  expect(view.queryByText("First result")).toBeNull();
  fireEvent.click(view.getByText("Export"));
  flush();
  expect(view.getByText(/Continued/)).toBeTruthy();
  const latest = within(view.getByRole("region", { name: "Latest report" }));
  expect(latest.getByText("1 min ago")).toBeTruthy();
  tick(240_000);
  flush();
  expect(latest.getByText("2 min ago")).toBeTruthy();
  expect(latest.getByText(/Long/).classList.contains("truncate")).toBe(false);
  expect(view.getByText("First result")).toBeTruthy();
  expect(view.queryByText("Private")).toBeNull();
  expect(view.queryByRole("button", { name: /Open file/ })).toBeNull();
  changeSpace("B");
  flush();
  expect(view.queryByText("First result")).toBeNull();
  expect(view.getByText("Other Space")).toBeTruthy();
});

it("opens only the referenced previous artifact in scope, skipping missing runs", () => {
  const { view, send } = mount(["missing", "first", "second"], true);
  fireEvent.click(view.getByText("Export"));
  flush();
  expect(view.getByText("first.md")).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: /Open file/ }));
  expect(send).toHaveBeenCalledWith(
    expect.objectContaining({
      kind: "resolveArtifact",
      spaceId: "A",
      runId: "first",
      revision: 0,
      artifact: "first.md",
    }),
  );
});

it("does not infer continuity or another task's report from a reused tab", () => {
  const { view } = mount(["first"]);
  fireEvent.click(view.getByText("Export"));
  flush();
  expect(view.getByText(/First result/)).toBeTruthy();
  expect(view.queryByText(/Long|Continued|New conversation/)).toBeNull();
});

it("uses the explicit new flag even on an existing tab", () => {
  const { view } = mount(["first", "second"], false, "new");
  fireEvent.click(view.getByText("Export"));
  flush();
  expect(view.getByText(/New conversation/)).toBeTruthy();
});

it("leaves absent history empty", () => {
  const { view } = mount(["missing"]);
  fireEvent.click(view.getByText("Export"));
  flush();
  expect(
    view.queryByText(/earlier attempt|First result|Long|Continued/),
  ).toBeNull();
});

it("marks an older report when the newest attempt is missing", () => {
  const { view } = mount(["first", "missing"]);
  fireEvent.click(view.getByText("Export"));
  flush();
  const result = view.getByRole("region", { name: "From an earlier attempt · shared" });
  expect(result.textContent).toContain("First result");
});

it("keeps fallback reports in history and out of the current result", () => {
  const { view } = mount(["first", "second", "missing"]);
  fireEvent.click(view.getByText("Export"));
  flush();
  expect(view.getByText("First result").closest("details")?.textContent).toContain("1 earlier attempt");
  expect(view.queryByText(/Long/)).toBeNull();
});
