import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush, onCleanup } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { MISSING_NOTICE } from "../TaskRow";
import WorkerPanel, {
  type Reach,
  type WorkerPanelProps,
  type WorkerRequest,
  type WorkerResult,
} from "../WorkerPanel";

const topics = vi.hoisted(() => ({
  names: [] as string[],
  value: (() => undefined) as () => unknown,
  publish: (_value: unknown) => {},
}));
vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => undefined,
  useTopic: (name: string) => {
    if (name.startsWith("chat:")) return { value: undefined };
    topics.names.push(name);
    onCleanup(() => topics.names.splice(topics.names.indexOf(name), 1));
    return {
      get value() {
        return topics.value();
      },
    };
  },
}));
vi.mock("@/features/agents", () => ({
  agentSettings: () => undefined,
  enabledAgentProfiles: () => [
    {
      id: "claude",
      icon: "claude",
      label: "Claude",
      command: "claude --full",
      enabled: true,
      workspaceCommands: {},
    },
    {
      id: "codex",
      icon: "codex",
      label: "Codex",
      command: "codex --safe",
      enabled: true,
      workspaceCommands: {},
    },
  ],
}));

let boot = "";
let boots = 0;
beforeEach(() => {
  boot = `boot-${++boots}`;
  const [value, setValue] = createSignal<unknown>();
  topics.value = value;
  topics.publish = (next) => {
    setValue(next);
    flush();
  };
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});
const settle = async () => {
  await new Promise((resolve) => setTimeout(resolve));
  flush();
};

type Handle = (
  request: WorkerRequest,
) => WorkerResult | Promise<WorkerResult> | undefined;

async function mount(options: {
  initial: WorkerResult;
  handle?: Handle;
  props?: Partial<WorkerPanelProps>;
}) {
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
    async (request) => {
      const custom = options.handle?.(request);
      if (custom !== undefined) return await custom;
      if (request.kind === "list") return options.initial;
      return { runs: options.initial.runs ?? [] };
    },
  );
  const focus = vi.fn();
  const view = render(() => (
    <WorkerPanel
      spaceId="A"
      name="A"
      activationEpoch={1}
      bootId={boot}
      send={send}
      focus={focus}
      close={vi.fn()}
      {...options.props}
    />
  ));
  flush();
  await settle();
  return { view, send, focus };
}

type Mounted = Awaited<ReturnType<typeof mount>>;
const kinds = (send: Mounted["send"]) =>
  send.mock.calls.map(([request]) => request.kind);

const base: WorkerResult = {
  runs: [],
  canStart: true,
  canManage: true,
  coordinatorState: {
    state: "running",
    name: "coordinator",
    provider: "claude",
    tabId: 5,
  },
};

it("groups each state, hides empty groups, and shows the coordinator line", async () => {
  const started = Date.now() - 24 * 60_000;
  const initial: WorkerResult = {
    ...base,
    approval: "always",
    canSetApproval: true,
    coordinatorState: { ...base.coordinatorState!, startedAt: started },
    allowed: {
      atOnce: 3,
      total: 10,
      used: 2,
      providers: ["claude", "codex"],
    },
    canAllow: true,
    canClear: true,
    runs: [
      {
        runId: "rq",
        tabName: "asker",
        title: "Question task",
        status: "question",
        revision: 1,
        canTakeover: false,
        report: "keep CSV?",
      },
      {
        runId: "rr",
        tabName: "runner",
        title: "Running task",
        status: "running",
        revision: 1,
        canTakeover: false,
        tabId: 8,
        provider: "claude",
      },
      {
        runId: "rf",
        tabName: "failer",
        title: "Failed run task",
        status: "failed",
        revision: 1,
        canTakeover: false,
        report: "crashed",
      },
    ],
    finished: [
      {
        taskId: "f1",
        title: "Done task",
        tabName: "one",
        provider: "claude",
        state: "done",
        report: "All pass",
        startedAt: Date.now() - 600_000,
        endedAt: Date.now() - 300_000,
      },
      {
        taskId: "f2",
        title: "Stopped task",
        tabName: "two",
        provider: "codex",
        state: "stopped",
      },
      {
        taskId: "f3",
        title: "Failed task",
        tabName: "three",
        provider: "codex",
        state: "failed",
        report: "Docs missing",
      },
      {
        taskId: "f4",
        title: "Ended task",
        tabName: "four",
        state: "ended",
      },
      {
        taskId: "f5",
        title: "Unknown task",
        tabName: "five",
        state: "unknown",
      },
    ],
  };
  const { view, send } = await mount({ initial });
  expect(view.queryByText(/coordinator · running/)).toBeNull();
  expect(
    view.getByText(
      "Allowed for this session: Claude and Codex, 3 at once, 2 of 10 used.",
    ),
  ).toBeTruthy();
  const needs = view.getByRole("region", { name: "Needs you" });
  expect(within(needs).getByText("Question task")).toBeTruthy();
  const running = view.getByRole("region", { name: "Running" });
  expect(within(running).getByText("Running task")).toBeTruthy();
  const done = view.getByRole("region", { name: "Finished" });
  for (const title of [
    "Done task",
    "Stopped task",
    "Failed task",
    "Ended task",
    "Unknown task",
    "Failed run task",
  ]) {
    expect(within(done).getByText(title)).toBeTruthy();
  }
  expect(within(done).getByText("Done.")).toBeTruthy();
  expect(within(done).getAllByText("Failed.").length).toBeGreaterThan(0);
  expect(within(done).getByText("Stopped.")).toBeTruthy();
  expect(
    within(done).getAllByText("Ended with Tyller, result unknown").length,
  ).toBe(2);
  fireEvent.click(view.getByRole("button", { name: "End" }));
  await waitFor(() => expect(kinds(send)).toContain("endAllow"));
  await settle();
  cleanup();
  const onlyRunning = await mount({
    initial: {
      ...base,
      runs: [
        {
          runId: "rr",
          tabName: "runner",
          status: "running",
          revision: 1,
          canTakeover: false,
        },
      ],
    },
  });
  expect(
    onlyRunning.view.queryByRole("region", { name: "Needs you" }),
  ).toBeNull();
  expect(
    onlyRunning.view.queryByRole("region", { name: "Finished" }),
  ).toBeNull();
  expect(
    onlyRunning.view.getByRole("region", { name: "Running" }),
  ).toBeTruthy();
});

it("opens a tab, takes over, returns, confirms a stop once, and shows messages in the opened row", async () => {
  const run = {
    runId: "r1",
    tabName: "backend",
    title: "Run task",
    status: "running",
    revision: 3,
    canTakeover: true,
    canReturn: true,
    canStop: true,
    tabId: 8,
    canSend: true,
    provider: "claude",
    artifact: "src/lib.rs",
    messages: [{ sender: "coordinator", text: "look here" }],
  };
  const onOpenFile = vi.fn();
  const initial: WorkerResult = { ...base, runs: [run] };
  const { view, send, focus } = await mount({
    initial,
    props: { onOpenFile },
    handle: (request) =>
      request.kind === "list"
        ? initial
        : request.kind === "resolveArtifact"
          ? { runs: [], path: "/root/src/lib.rs" }
          : request.kind === "stopRun"
            ? { runs: [] }
            : { runs: [run] },
  });
  const running = view.getByRole("region", { name: "Running" });
  fireEvent.click(within(running).getByRole("button", { name: "Open tab" }));
  expect(focus).toHaveBeenCalledWith(8);
  fireEvent.click(view.getByRole("button", { name: "Take over" }));
  await waitFor(() => expect(kinds(send)).toContain("takeover"));
  await settle();
  expect(
    send.mock.calls.find(([r]) => r.kind === "takeover")![0],
  ).toMatchObject({
    kind: "takeover",
    runId: "r1",
    revision: 3,
  });
  fireEvent.click(view.getByRole("button", { name: /Return to coordinator/ }));
  await waitFor(() => expect(kinds(send)).toContain("returnRun"));
  await settle();
  expect(view.queryByText(/look here/)).toBeNull();
  fireEvent.click(view.getByRole("button", { name: /Run task/ }));
  flush();
  expect(view.getByText(/look here/)).toBeTruthy();
  fireEvent.click(
    view.getByRole("button", { name: "Open artifact src/lib.rs for backend" }),
  );
  await waitFor(() =>
    expect(onOpenFile).toHaveBeenCalledWith("/root/src/lib.rs"),
  );
  fireEvent.click(view.getByRole("button", { name: "Stop backend" }));
  flush();
  const group = view.getByRole("group", { name: "Confirm stop backend" });
  expect(group.textContent).toContain("unsaved work");
  fireEvent.click(view.getByRole("button", { name: "Cancel" }));
  flush();
  expect(
    view.queryByRole("group", { name: "Confirm stop backend" }),
  ).toBeNull();
  expect(kinds(send).filter((kind) => kind === "stopRun")).toHaveLength(0);
  fireEvent.click(view.getByRole("button", { name: "Stop backend" }));
  flush();
  const confirm = view.getByRole("button", { name: "Confirm stop" });
  fireEvent.click(confirm);
  fireEvent.click(confirm);
  await waitFor(() => expect(kinds(send)).toContain("stopRun"));
  await settle();
  const stops = send.mock.calls.filter(([r]) => r.kind === "stopRun");
  expect(stops).toHaveLength(1);
  expect(stops[0][0]).toMatchObject({
    kind: "stopRun",
    runId: "r1",
    revision: 3,
  });
});

it("continues a finished task in its row with agent, model, role, title and origin", async () => {
  const initial: WorkerResult = {
    ...base,
    canClear: true,
    finished: [
      {
        taskId: "t1",
        title: "Fix CSV",
        tabName: "backend",
        provider: "claude",
        model: "opus",
        role: "reviewer",
        state: "done",
        report: "done",
        artifact: "out/report.md",
      },
    ],
  };
  const { view, send } = await mount({
    initial,
    handle: (request) =>
      request.kind === "list"
        ? initial
        : request.kind === "reserve"
          ? { runs: [], approvalId: "ticket" }
          : { runs: [] },
  });
  fireEvent.click(view.getByText("Fix CSV"));
  flush();
  expect(view.getByText("out/report.md")).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Continue" }));
  flush();
  const box = view.getByRole("group", { name: "Continue" });
  expect(box.closest("article")!.textContent).toContain("Fix CSV");
  expect(
    within(box).getByText("Fix CSV · backend · Claude · opus · reviewer"),
  ).toBeTruthy();
  expect(within(box).queryByRole("combobox")).toBeNull();
  fireEvent.input(within(box).getByRole("textbox"), {
    target: { value: "Do it again" },
  });
  flush();
  fireEvent.click(within(box).getByRole("button", { name: "Start" }));
  await waitFor(() => expect(kinds(send)).toContain("reserve"));
  expect(send.mock.calls.find(([r]) => r.kind === "reserve")![0]).toMatchObject(
    {
      kind: "reserve",
      members: [
        {
          provider: "claude",
          model: "opus",
          role: "reviewer",
          title: "Fix CSV",
          origin: "t1",
          brief: "Do it again",
        },
      ],
    },
  );
});

it("updates the elapsed time once a minute and only while open", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-01-01T12:00:00Z"));
  const started = Date.now();
  const initial: WorkerResult = {
    ...base,
    finished: [
      {
        taskId: "t1",
        title: "Old task",
        tabName: "one",
        provider: "claude",
        state: "done",
        report: "ok",
        startedAt: started - 10 * 60_000,
        endedAt: started - 4 * 60_000,
      },
    ],
  };
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
    async (request) => (request.kind === "list" ? initial : { runs: [] }),
  );
  const view = render(() => (
    <WorkerPanel
      spaceId="A"
      name="A"
      activationEpoch={1}
      bootId={boot}
      send={send}
      focus={vi.fn()}
      close={vi.fn()}
    />
  ));
  flush();
  await Promise.resolve();
  await Promise.resolve();
  flush();
  expect(view.getByText(/4 min ago/)).toBeTruthy();
  await vi.advanceTimersByTimeAsync(30_000);
  flush();
  expect(view.getByText(/4 min ago/)).toBeTruthy();
  await vi.advanceTimersByTimeAsync(30_000);
  flush();
  expect(view.getByText(/5 min ago/)).toBeTruthy();
  view.unmount();
  expect(vi.getTimerCount()).toBe(0);
});

it("shows each paste state line in the right group with the right buttons", async () => {
  const lines: Record<string, string> = {
    typing: "Tyller is giving this agent its task. Do not type there yet.",
    not_ready:
      "The agent was not ready for text in time. Copy the task and paste it.",
    question:
      "The agent seems to ask something first. Answer it, then paste the task.",
    typed:
      "You typed in this terminal, so Tyller stopped. Paste the task when you are ready.",
    pasted:
      "The task may already be in the terminal. Check it there, then press Enter.",
  };
  const mountPaste = async (pasteState?: string) =>
    mount({
      initial: {
        ...base,
        runs: [
          {
            runId: "rp",
            tabName: "waiting",
            title: "Paste task",
            status: "waiting_paste",
            revision: 1,
            canTakeover: false,
            tabId: 9,
            brief: "Do the thing",
            ...(pasteState !== undefined
              ? { pasteState: pasteState as never }
              : {}),
          },
        ],
      },
    });
  let mounted = await mountPaste("typing");
  const running = mounted.view.getByRole("region", { name: "Running" });
  expect(mounted.view.queryByRole("region", { name: "Needs you" })).toBeNull();
  expect(within(running).getByText("Paste task")).toBeTruthy();
  expect(within(running).getByText(lines.typing)).toBeTruthy();
  expect(
    within(running).getByText(lines.typing).getAttribute("aria-live"),
  ).toBe("polite");
  expect(
    within(running).queryByRole("button", { name: "Copy & open tab" }),
  ).toBeNull();
  cleanup();

  for (const state of ["not_ready", "question", "typed"]) {
    mounted = await mountPaste(state);
    const needs = mounted.view.getByRole("region", { name: "Needs you" });
    expect(within(needs).getByText(lines[state])).toBeTruthy();
    expect(
      within(needs).getByRole("button", { name: "Copy & open tab" }),
    ).toBeTruthy();
    expect(
      within(needs).queryByRole("button", { name: /pasted|sent/ }),
    ).toBeNull();
    cleanup();
  }

  mounted = await mountPaste("pasted");
  const pasted = mounted.view.getByRole("region", { name: "Needs you" });
  expect(within(pasted).getByText(lines.pasted)).toBeTruthy();
  expect(
    within(pasted).getByRole("button", { name: "Copy & open tab" }),
  ).toBeTruthy();
  expect(
    within(pasted).queryByRole("button", { name: /pasted|sent/ }),
  ).toBeNull();
  cleanup();

  for (const state of [undefined, "sideways"]) {
    mounted = await mountPaste(state);
    const needs = mounted.view.getByRole("region", { name: "Needs you" });
    expect(
      within(needs).getByText(
        /^Copy the task, then .* and Enter in "waiting"\.$/,
      ),
    ).toBeTruthy();
    expect(
      within(needs).getByRole("button", { name: "Copy & open tab" }),
    ).toBeTruthy();
    expect(
      within(needs).queryByRole("button", { name: /pasted|sent/ }),
    ).toBeNull();
    for (const line of Object.values(lines))
      expect(within(needs).queryByText(line)).toBeNull();
    cleanup();
  }
});

it("shows no restart or worker buttons without rights", async () => {
  const initial: WorkerResult = {
    runs: [
      {
        runId: "r1",
        tabName: "one",
        status: "running",
        revision: 1,
        canTakeover: false,
        canStop: false,
      },
    ],
    finished: [
      {
        taskId: "t1",
        title: "Done",
        tabName: "two",
        provider: "claude",
        state: "done",
      },
    ],
    canStart: false,
    canManage: false,
    canClear: false,
    allowed: { atOnce: 3, total: 10, used: 0, providers: ["claude"] },
    canAllow: false,
  };
  const { view } = await mount({
    initial,
    props: { agents: [{ tabId: 1, pane: 2, name: "Claude", status: "idle" }] },
  });
  expect(view.queryByText(/permission to manage this Space/)).toBeNull();
  for (const name of [
    "Start",
    "Let it use workers",
    "New task",
    "Continue",
    "Clear",
    "End",
    "Stop one",
  ]) {
    expect(view.queryByRole("button", { name })).toBeNull();
  }
  cleanup();
  const oldHost = await mount({
    initial: {
      runs: [
        {
          runId: "r1",
          tabName: "one",
          status: "running",
          revision: 1,
          canTakeover: false,
          provider: "claude",
        },
      ],
      canManage: true,
      coordinator: 4,
      coordinatorName: "lead",
    },
  });
  expect(oldHost.view.queryByText("Coordinator · lead")).toBeNull();
  expect(oldHost.view.getByText("one")).toBeTruthy();
});

it("moves a complete run to Done and keeps open tab, stop and follow up", async () => {
  const run = {
    runId: "r1",
    tabName: "done-next",
    title: "Finished task",
    status: "complete",
    complete: true,
    revision: 2,
    canTakeover: false,
    canStop: true,
    tabId: 8,
    provider: "claude",
  };
  const { view, focus } = await mount({ initial: { ...base, runs: [run] } });
  expect(view.queryByRole("region", { name: "Running" })).toBeNull();
  const done = view.getByRole("region", { name: "Finished" });
  expect(within(done).getByText("Finished task")).toBeTruthy();
  fireEvent.click(within(done).getByRole("button", { name: "Open tab" }));
  expect(focus).toHaveBeenCalledWith(8);
  expect(
    within(done).getByRole("button", { name: "Stop done-next" }),
  ).toBeTruthy();
  fireEvent.click(within(done).getByRole("button", { name: "Continue" }));
  flush();
  expect(view.getByText("Finished task · done-next · Claude")).toBeTruthy();
  expect(
    view.getByText("If done-next is still running, approving ends it first."),
  ).toBeTruthy();
});

it("leaves control size to panel-controls.css instead of old per-control classes", async () => {
  const initial: WorkerResult = {
    ...base,
    finished: [
      {
        taskId: "t1",
        title: "Done task",
        tabName: "one",
        provider: "claude",
        state: "done",
      },
    ],
  };
  const { view } = await mount({
    initial,
    props: { worktreeRoot: "/work", onOpenWorktree: vi.fn() },
  });
  const title = view.getByText("Done task");
  expect(title.closest("button")?.className).not.toContain("pointer-coarse");
  const trees = view.getByText("Isolated Git worktrees");
  expect(trees.className).not.toContain("pointer-coarse");
  expect(view.queryByRole("button", { name: "New task" })).toBeNull();
});

it("shows one reach notice per worker only in its state and removes it on connected", async () => {
  let reach: Reach | undefined = "waiting";
  const send = vi.fn<(request: WorkerRequest) => Promise<WorkerResult>>(
    async (request) =>
      request.kind === "list"
        ? {
            runs: [
              {
                runId: "r1",
                tabName: "backend",
                title: "Run task",
                status: "running",
                revision: 1,
                canTakeover: false,
                provider: "codex",
                ...(reach ? { reach } : {}),
              },
            ],
            canStart: true,
            canManage: true,
          }
        : { runs: [] },
  );
  const view = render(() => (
    <WorkerPanel
      spaceId="A"
      name="A"
      activationEpoch={1}
      bootId={boot}
      send={send}
      focus={vi.fn()}
      close={vi.fn()}
    />
  ));
  flush();
  await settle();
  expect(view.queryByText(MISSING_NOTICE)).toBeNull();
  reach = "missing";
  topics.publish({ activationEpoch: 1, revision: 1 });
  await settle();
  const line = view.getByText(MISSING_NOTICE);
  expect(line.getAttribute("role")).toBe("status");
  expect(line.getAttribute("aria-live")).toBe("polite");
  expect(line.className).toContain("break-words");
  expect(view.getAllByText(MISSING_NOTICE)).toHaveLength(1);
  reach = "stopped_early";
  topics.publish({ activationEpoch: 1, revision: 2 });
  await settle();
  expect(
    view.getByText(
      "Codex stopped right after it started. Its terminal shows why; an update may help.",
    ),
  ).toBeTruthy();
  expect(view.queryByText(MISSING_NOTICE)).toBeNull();
  reach = "connected";
  topics.publish({ activationEpoch: 1, revision: 3 });
  await settle();
  expect(view.queryByText(MISSING_NOTICE)).toBeNull();
  expect(view.queryByText(/stopped right after it started/)).toBeNull();
  reach = undefined;
  topics.publish({ activationEpoch: 1, revision: 4 });
  await settle();
  expect(view.queryByText(MISSING_NOTICE)).toBeNull();
});

it("opens the file of a finished worker through the host on an older list", async () => {
  const onOpenFile = vi.fn();
  const initial: WorkerResult = {
    ...base,
    runs: [],
    finished: [
      {
        taskId: "old",
        title: "Old task",
        tabName: "backend",
        state: "done",
        artifact: "out/result.txt",
        startedAt: 1,
        endedAt: 2,
      },
    ],
  };
  const { view, send } = await mount({
    initial,
    props: { onOpenFile },
    handle: (request) =>
      request.kind === "resolveArtifact"
        ? { path: "/space/out/result.txt" }
        : initial,
  });
  fireEvent.click(view.getByRole("button", { name: "View result" }));
  flush();
  fireEvent.click(
    view.getByRole("button", { name: "Open artifact out/result.txt" }),
  );
  await waitFor(() =>
    expect(onOpenFile).toHaveBeenCalledWith("/space/out/result.txt"),
  );
  expect(
    send.mock.calls.find(([r]) => r.kind === "resolveArtifact")![0],
  ).toMatchObject({ runId: "old", artifact: "out/result.txt" });
});

it("names the coordinator's stop in the row and opens the task a tab asks for", async () => {
  const task = (id: number, note: string, status: "waiting" | "done") => ({
    id,
    title: `Task ${id}`,
    status,
    note,
    revision: 1,
    runs: [`r${id}`],
  });
  const ended = (id: number, stoppedBy?: "coordinator") => ({
    taskId: `r${id}`,
    tabName: `w${id}`,
    state: "stopped",
    report: `Result ${id}`,
    stoppedBy,
  });
  const { view } = await mount({
    initial: {
      runs: [],
      tasks: [
        task(1, "Reported, coordinator checks it", "waiting"),
        task(2, "Stopped by the coordinator", "waiting"),
        task(3, "Stopped", "waiting"),
        task(4, "", "done"),
      ],
      finished: [
        ended(1, "coordinator"),
        ended(2, "coordinator"),
        ended(3),
        ended(4, "coordinator"),
      ],
    },
    props: { openRun: { runId: "r4" } },
  });
  await settle();
  await settle();
  const note = (id: number) =>
    view.container.querySelector(`[data-task-id="${id}"] [data-task-note]`)
      ?.textContent;
  expect(note(1)).toBe(
    "Reported, coordinator checks it. Stopped by the coordinator",
  );
  expect(note(2)).toBe("Stopped by the coordinator");
  expect(note(3)).toBe("Stopped");
  expect(note(4)).toBe("Stopped by the coordinator");
  expect(view.getByText("Result 4")).toBeTruthy();
  expect(view.queryByText("Result 1")).toBeNull();
});

it("shows wrapping acceptance criteria under the reason only when expanded", async () => {
  const doneMeans = "a".repeat(240);
  const { view } = await mount({
    initial: {
      runs: [],
      tasks: [
        {
          id: 1,
          title: "Export",
          status: "waiting",
          revision: 1,
          runs: [],
          note: "Review",
          doneMeans,
        },
      ],
    },
  });
  await settle();
  expect(view.queryByText("Done means")).toBeNull();
  view.getByText("Export").click();
  await settle();
  const fold = view.getByText("Done means").closest("details");
  // Nothing was made yet, so what it takes is the most useful part.
  expect(fold?.open).toBe(true);
  expect(view.getByText(doneMeans).className).toContain(
    "overflow-wrap:anywhere",
  );
  expect(view.container.querySelector("[data-task-note]")?.textContent).toBe(
    "ReviewWith a new worker · no idle worker",
  );
});

it("keeps a worker report that the Coordinator reviews out of Needs you", async () => {
  const { view } = await mount({
    initial: {
      runs: [],
      tasks: [
        {
          id: 1,
          title: "Read marker",
          status: "waiting",
          revision: 1,
          runs: ["worker"],
          note: "Reported, coordinator checks it",
          setBy: "tyller",
        },
      ],
    },
  });
  await settle();
  expect(view.queryByRole("heading", { name: /Needs you/ })).toBeNull();
  expect(view.getByRole("heading", { name: /Waiting/ })).toBeTruthy();
  expect(view.getByText("Ready for review")).toBeTruthy();
});

it("shows waiting tasks without a question as waiting, not as needing the owner", async () => {
  const { view } = await mount({
    initial: {
      runs: [],
      tasks: [
        {
          id: 1,
          title: "Verify output",
          status: "waiting",
          revision: 2,
          runs: ["lost"],
          note: "Tyller restarted, result unknown",
          setBy: "tyller",
        },
        {
          id: 2,
          title: "Get feedback",
          status: "waiting",
          revision: 1,
          runs: [],
        },
      ],
    },
  });
  await settle();
  expect(view.queryByRole("heading", { name: /Needs you/ })).toBeNull();
  expect(view.getByRole("heading", { name: /Waiting/ }).textContent).toContain(
    "2",
  );
  expect(view.queryByRole("heading", { name: /Running/ })).toBeNull();
  expect(view.getByText("Needs check")).toBeTruthy();
  expect(view.container.querySelector("[data-accent=needs_you]")).toBeNull();
});

it("reads older closed tasks page by page and keeps them while the list changes", async () => {
  const done = (id: number, title: string) => ({
    id,
    title,
    status: "done" as const,
    note: "",
    setBy: "person" as const,
    revision: 2,
    runs: [],
    createdAt: id,
    updatedAt: id,
  });
  let tasks = [done(9, "Newest"), done(8, "Leaves the list")];
  let refuse = true;
  const { view, send } = await mount({
    initial: { ...base },
    handle: (request) => {
      if (request.kind === "list") return { ...base, tasks, closedMore: true };
      if (request.kind !== "closedTasks") return undefined;
      if (refuse) throw { code: "forbidden", message: "unavailable" };
      return request.before === undefined
        ? { closed: [done(7, "Older")], closedNext: 5 }
        : { closed: [done(2, "Oldest")] };
    },
  });
  expect(view.getByText("2+")).toBeTruthy();
  expect(view.queryByRole("button", { name: "Show more" })).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Show" }));
  await settle();

  fireEvent.click(view.getByRole("button", { name: "Show more" }));
  await waitFor(() => expect(view.getByRole("alert")).toBeTruthy());
  refuse = false;
  fireEvent.click(view.getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(view.getByText("Older")).toBeTruthy());
  expect(view.queryByRole("alert")).toBeNull();
  expect(view.getByText("3+")).toBeTruthy();

  fireEvent.click(view.getByRole("button", { name: "Show more" }));
  await waitFor(() => expect(view.getByText("Oldest")).toBeTruthy());
  expect(view.queryByRole("button", { name: "Show more" })).toBeNull();
  const asked = send.mock.calls
    .map(([r]) => r)
    .filter((r) => r.kind === "closedTasks");
  expect(asked.map((r) => r.before)).toEqual([undefined, undefined, 5]);

  // The host moved one to the archive after it was read here.
  tasks = [done(10, "Just closed"), done(9, "Newest")];
  topics.publish({ activationEpoch: 1, revision: 2 });
  await waitFor(() => expect(view.getByText("Just closed")).toBeTruthy());
  expect(view.getByText("Leaves the list")).toBeTruthy();
  expect(view.getByText("5")).toBeTruthy();
});

it("opens a task that asks the owner at its question, not on a choice", async () => {
  const scroll = vi.fn();
  const previous = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = scroll;
  const task = (id: number, status: "needs_you" | "in_progress") => ({
    id,
    title: `Task ${id}`,
    status,
    note: "",
    setBy: "agent" as const,
    revision: 2,
    runs: [],
    decision:
      status === "needs_you"
        ? {
            revision: 2,
            question: `Which ${id}?`,
            choices: ["A", "B"],
            confirm: false,
          }
        : undefined,
  });
  const props = (taskId: number) => ({
    key: "here",
    openRun: { taskId, key: "here" },
  });
  const tasks = [
    task(1, "needs_you"),
    task(2, "needs_you"),
    task(3, "in_progress"),
  ];
  const first = await mount({ initial: { ...base, tasks }, props: props(2) });
  await waitFor(() =>
    expect(document.activeElement).toBe(
      first.view.container.querySelector('[data-owner-question="2"]'),
    ),
  );
  expect(document.activeElement?.textContent).toContain("Which 2?");
  expect(scroll.mock.contexts.at(-1)).toBe(document.activeElement);
  cleanup();
  const second = await mount({ initial: { ...base, tasks }, props: props(3) });
  await settle();
  expect(second.view.container.contains(document.activeElement)).toBe(false);
  expect(scroll).toHaveBeenLastCalledWith({ block: "nearest" });
  Element.prototype.scrollIntoView = previous;
});

it("reads older pages until the task that was opened elsewhere is there", async () => {
  const done = (id: number, title: string) => ({
    id,
    title,
    status: "done" as const,
    note: "",
    setBy: "person" as const,
    revision: 2,
    runs: [],
    createdAt: id,
    updatedAt: id,
  });
  const { view, send } = await mount({
    initial: { ...base },
    props: { key: "here", openRun: { taskId: 2, key: "here" } },
    handle: (request) => {
      if (request.kind === "list")
        return { ...base, tasks: [done(9, "Newest")], closedMore: true };
      if (request.kind !== "closedTasks") return undefined;
      return request.before === undefined
        ? { closed: [done(7, "Older")], closedNext: 5 }
        : { closed: [done(2, "Wanted")], closedNext: 1 };
    },
  });
  await waitFor(() => expect(view.getByText("Wanted")).toBeTruthy());
  await settle();
  expect(kinds(send).filter((kind) => kind === "closedTasks")).toHaveLength(2);
});

it("cleans up only after a preview, exports exactly that first and drops older pages", async () => {
  const done = (id: number, title: string) => ({
    id,
    title,
    status: "done" as const,
    note: "",
    setBy: "person" as const,
    revision: 2,
    runs: [],
    createdAt: id,
    updatedAt: id,
  });
  const at = new Date(2027, 0, 5, 12).getTime();
  let left: Partial<WorkerResult> = {
    canClear: true,
    tasks: [done(9, "Newest")],
    closedMore: true,
    cleanupAt: at,
    cleaned: 0,
  };
  const preview = { until: 77, digest: "d", auto: true, autoFrom: at };
  const { view, send } = await mount({
    initial: { ...base },
    handle: (request) => {
      const { kind } = request as { kind: string };
      if (kind === "list") return { ...base, ...left };
      if (kind === "closedTasks") return { closed: [done(2, "Old one")] };
      if (kind === "previewCleanup")
        return { ...preview, count: left.cleaned ? 0 : 1 } as never;
      if (kind === "setCleanup") return { auto: false } as never;
      if (kind === "applyCleanup") {
        left = { ...left, cleanupAt: null, cleaned: 1 };
        return { removed: 1 } as never;
      }
      return undefined;
    },
  });
  await waitFor(() =>
    expect(view.getByText(/will be\s+removed from/)).toBeTruthy(),
  );
  fireEvent.click(view.getByRole("button", { name: "Show" }));
  await settle();
  fireEvent.click(view.getByRole("button", { name: "Show more" }));
  await waitFor(() => expect(view.getByText("Old one")).toBeTruthy());

  fireEvent.click(view.getByRole("button", { name: "Clean up" }));
  const remove = await screen.findByRole("button", { name: "Remove 1 task" });
  expect(kinds(send)).not.toContain("applyCleanup");
  fireEvent.click(screen.getByRole("switch"));
  await waitFor(() => expect(kinds(send)).toContain("setCleanup"));
  await waitFor(() =>
    expect((remove as HTMLButtonElement).disabled).toBe(false),
  );
  fireEvent.click(remove);
  await waitFor(() => expect(screen.getByText("Removed 1 task")).toBeTruthy());
  const applied = send.mock.calls
    .map(([r]) => r as object)
    .find((r) => "digest" in r);
  expect(applied).toMatchObject({
    kind: "applyCleanup",
    until: 77,
    digest: "d",
  });

  topics.publish({ activationEpoch: 1, revision: 3 });
  await waitFor(() => expect(view.queryByText("Old one")).toBeNull());
  expect(view.queryByText(/will be\s+removed from/)).toBeNull();
});

it("keeps every open decision in Needs you and suggests a different task in this Space", async () => {
  const tasks = [1, 2, 3, 4].map((id) => ({
    id,
    revision: 1,
    title: "Export",
    status: "needs_you" as const,
    decision: {
      revision: 1,
      question: `Include list ${id}?`,
      confirm: false,
      choices: ["Yes", "No"],
    },
  }));
  const { view } = await mount({
    initial: {
      ...base,
      tasks: [
        ...tasks,
        { id: 5, title: "Export", status: "planned", revision: 1 },
      ],
    },
  });
  const strip = within(view.getByRole("region", { name: "Suggestions" }));
  expect(strip.getByRole("button", { name: "Open #5 Export" })).toBeTruthy();
  expect(strip.getAllByRole("listitem")).toHaveLength(1);
  expect(view.getAllByRole("region", { name: "Needs you" })).toHaveLength(4);
  for (const task of tasks)
    expect(view.getAllByText(task.decision.question)).toHaveLength(1);
});

it("puts a failure after the decisions in Needs you, and suggestions after the open work", async () => {
  const { view } = await mount({
    initial: {
      ...base,
      tasks: [
        { id: 1, title: "Build", status: "waiting", attention: "failed", revision: 1 },
        { id: 2, title: "Choose", status: "needs_you", revision: 1 },
        { id: 3, title: "Deploy", status: "waiting", revision: 1 },
        { id: 4, title: "Later", status: "planned", revision: 1 },
      ],
    },
  });
  expect(
    [...view.container.querySelectorAll("h3, [data-task-id], [aria-label=Suggestions]")]
      .map(
        (item) =>
          (item as HTMLElement).dataset.taskId ??
          item.getAttribute("aria-label") ??
          item.textContent,
      )
      .filter((name) => name !== "Finished"),
  ).toEqual([
    "Needs you1 · 1 failed", "2", "1", "Waiting1", "3", "Suggestions", "Planned1", "4",
  ]);
  const failed = view.container.querySelector("[data-task-id='1']");
  expect(failed?.querySelector(".task-pill")?.textContent).toBe("Failed");
});
