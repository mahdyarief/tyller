import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { canFollowUp } from "../WorkerHandoff";
import WorkerPanel, {
  type Run,
  type WorkerRequest,
  type WorkerResult,
} from "../WorkerPanel";

vi.mock("@/core/state", () => ({ useStateStreamToken: () => () => undefined, useTopic: () => ({ value: undefined }) }));
vi.mock("@/features/agents", () => ({
  agentSettings: () => undefined,
  enabledAgentProfiles: () => [
    {
      id: "codex",
      icon: "codex",
      label: "Codex",
      enabled: true,
      command: "codex",
      workspaceCommands: {},
    },
  ],
}));
afterEach(cleanup);

const failed: Run = {
  runId: "first",
  tabId: 4,
  tabName: "checks",
  provider: "codex",
  status: "failed",
  revision: 3,
  canTakeover: false,
  canStop: true,
  canRetry: true,
};

it("offers inspection only without a verified failed worker", () => {
  for (const patch of [
    { canRetry: undefined },
    { canStop: false },
    { tabId: undefined },
    { byHand: true },
    { status: "unknown" },
  ])
    expect(canFollowUp({ ...failed, ...patch })).toBe(false);
  expect(canFollowUp(undefined, "unknown")).toBe(false);
});

it("reviews one retry and keeps the failed attempt on the same task", async () => {
  let result: WorkerResult = {
    canStart: true,
    canManage: true,
    runs: [failed],
    tasks: [
      {
        id: 7,
        title: "Test CSV",
        status: "waiting",
        note: "",
        revision: 1,
        runs: ["first"],
      },
    ],
  };
  const send = vi.fn(async (req: WorkerRequest): Promise<WorkerResult> => {
    if (req.kind === "reserve")
      return { approvalId: "ticket", members: req.members };
    if (req.kind === "approve") {
      result = {
        ...result,
        runs: [
          {
            ...failed,
            runId: "next",
            status: "running",
            canRetry: false,
            retryOf: "first",
          },
        ],
        tasks: result.tasks?.map((task) => ({
          ...task,
          runs: ["first", "next"],
        })),
        finished: [
          { taskId: "first", state: "failed", report: "Check failed" },
        ],
      };
    }
    return result;
  });
  render(() => (
    <WorkerPanel
      spaceId="A"
      name="A"
      activationEpoch={1}
      bootId="retry"
      send={send}
      focus={vi.fn()}
      close={vi.fn()}
    />
  ));
  fireEvent.click(
    await screen.findByRole("button", { name: "More: Test CSV" }),
  );
  flush();
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Retry in existing tab" }),
  );
  flush();
  expect(screen.getByText(/Start ends the previous process/)).toBeTruthy();
  expect(send.mock.calls.some(([r]) => r.kind === "reserve")).toBe(false);
  fireEvent.input(screen.getByLabelText("What should it do next?"), {
    target: { value: "Fix CSV" },
  });
  flush();
  const start = within(
    screen.getByRole("group", { name: "Continue" }),
  ).getByRole("button", { name: "Start" });
  fireEvent.click(start);
  fireEvent.click(start);
  await waitFor(() =>
    expect(screen.queryByRole("group", { name: "Continue" })).toBeNull(),
  );
  expect(screen.getByText(/ · Retry/)).toBeTruthy();
  const requests = send.mock.calls
    .map(([r]) => r)
    .filter((r) => r.kind === "approve" || r.kind === "reserve");
  expect(requests.map((r) => r.kind)).toEqual(["reserve", "approve"]);
  for (const req of requests)
    expect(req).toMatchObject({
      members: [
        { origin: "first", retryOf: "first", task: 7, brief: "Fix CSV" },
      ],
    });
  fireEvent.click(screen.getByText("Test CSV"));
  flush();
  expect(screen.getByText("Check failed")).toBeTruthy();
});
