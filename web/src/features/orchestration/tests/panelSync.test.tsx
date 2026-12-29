import type { Tab_Serialize } from "@/core/commands";
import WorkspaceAgents from "@/features/sidebar/WorkspaceAgents";
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { TaskCard } from "../coordinator-chat/Events";
import { record } from "../coordinator-chat/fixtures";
import { statusLabel } from "../TaskStatus";
import WorkerPanel from "../WorkerPanel";
import type { WorkerSession } from "../workerSession";
import { createWorkerSnapshot, type TaskStatus, type WorkerResult } from "../workerSessionModel";
import { workerBoard } from "../workerStatus";

const topic = vi.hoisted(() => ({ revision: (): number => 0 }));
vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => undefined,
  useTopic: (key: string) => ({
    get value() {
      return key === "workers:a" ? { activationEpoch: 1, revision: topic.revision() } : undefined;
    },
  }),
}));
vi.mock("@/core/commands", () => ({ commands: {
  agentSessionsList: async () => ({ rows: [], more: false }),
} }));
afterEach(cleanup);

it("lists a legacy session as an ordinary terminal on both sides", async () => {
  const initial: WorkerResult = {
    coordinatorState: { tabId: 8, name: "Previous agent", state: "running", canStop: true },
    runs: [],
  };
  render(() => <>
    <WorkspaceAgents name="Test" spaceId="a" tabs={[]} open={vi.fn()} workers={workerBoard(initial)} />
    <WorkerPanel name="Test" bootId="boot" spaceId="a" activationEpoch={1}
      send={async () => initial} focus={vi.fn()} close={vi.fn()} openChat={vi.fn()} />
  </>);
  fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
  await screen.findByLabelText("Live terminals");
  expect(screen.getAllByText("Previous agent")).toHaveLength(2);
  expect(document.querySelector('[data-agent-row="other"]')?.textContent).toContain("Previous agent");
  expect(screen.queryByText(/Stop|Resume|Unbind|Replace|Terminal mode/)).toBeNull();
});

it("uses one task snapshot for a bot worker through launch, answer, completion and close", async () => {
  const snapshot = createWorkerSnapshot();
  const [revision, publish] = createSignal(0);
  topic.revision = revision;
  const stages: [TaskStatus, string][] = [
    ["planned", "starting"], ["in_progress", "running"], ["needs_you", "question"],
    ["done", "done"], ["done", "ended"],
  ];
  const send = async (): Promise<WorkerResult> => {
    const index = revision();
    const [status, phase] = stages[index];
    return {
      coordinatorState: { tabId: 8, name: "Old coordinator", state: "ended", canResume: true },
      tasks: [{ id: 1, title: "Read docs", runs: ["w"], revision: index, status }],
      runs: index === 4 ? [] : [{ tabId: 7, runId: "w", revision: index,
        tabName: "terminal", title: "stale title", status: phase, canTakeover: false }],
      ended: index === 4 ? [{ tabId: 7, pane: 1, runId: "w", by: "itself", reported: true, at: 1 }] : [],
    };
  };
  const tabs = [{ id: 7, kind: "terminal", title: "terminal" },
    { id: 8, kind: "terminal", title: "Old coordinator" },
    { id: 9, kind: "preview", title: "Coordinator" }] as Tab_Serialize[];
  render(() => <>
    <WorkspaceAgents name="Test" spaceId="a" tabs={tabs} open={vi.fn()}
      remoteTabs={tabs.map(t => ({ id: t.id, spaceId: "a", kind: t.kind, agent: { state: "idle" } })) as never}
      workers={workerBoard({ ...snapshot.catalog[0](), runs: snapshot.runs[0]() })} />
    <div data-testid="chat-card">
      <TaskCard session={{props:{},catalog:snapshot.catalog[0],runs:snapshot.runs[0]} as unknown as WorkerSession}
        row={{seq:1,record:record(1,""),events:[],worker:{kind:"worker",task:"1",run:"w",summary:""}}} />
    </div>
    <WorkerPanel name="Test" bootId="boot" spaceId="a" activationEpoch={1} snapshot={snapshot}
      send={send} focus={vi.fn()} close={vi.fn()} openChat={vi.fn()} />
  </>);
  const left = within(screen.getByLabelText("Terminal agents"));
  for (const [index, [status]] of stages.entries()) {
    publish(index);
    flush();
    await vi.waitFor(() => expect(snapshot.catalog[0]()?.tasks?.[0].revision).toBe(index));
    flush();
    const label = statusLabel(status);
    const card = screen.getByTestId("chat-card");
    expect(card.querySelector("[role=status]")?.getAttribute("data-task-status")).toBe(status);
    expect(card.textContent).toContain(["Starting", "Running", "Question", "Done", "Done"][index]);
    expect(screen.getByTestId("chat-card").textContent).toContain("Read docs");
    const task = document.querySelector("[data-task-id='1']");
    if (index < 3) {
      expect(task?.textContent).toContain("Read docs");
      expect(task?.querySelector("[data-status]")?.getAttribute("data-status")).toBe(status);
    }
    expect(left.queryByText("Old coordinator")).toBeNull();
    expect(left.queryByText("Coordinator")).toBeNull();
    expect(screen.queryByText("Resume")).toBeNull();
    const worker = left.queryByText("Read docs");
    if (index !== 4) expect(worker?.closest("button")?.getAttribute("aria-label")).toContain(label.toLowerCase());
    else expect(worker).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
    flush();
    const live = screen.queryByLabelText("Live terminals");
    if (index === 4) expect(live).toBeNull();
    else {
      expect(live?.textContent).toContain("Read docs");
      expect(live?.textContent).toContain(label);
    }
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
  }
});
