import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush, onCleanup, Show } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { approveGroup, errorText, sameReview } from "../approveGroup";
import WorkerPanel, {
  type Run,
  type TaskItem,
  type WorkerPanelProps,
  type WorkerRequest,
  type WorkerResult,
} from "../WorkerPanel";
import { DISPLAY_FIELDS, HOST_KEYS, refuseUnknown } from "./hostMember";

const topics = vi.hoisted(() => ({
  names: [] as string[],
  value: (() => undefined) as () => unknown,
  publish: (_value: unknown) => {},
}));
vi.mock("@/core/bindings", () => ({
  commands: { coordinatorChat: async () => (await import("../coordinator-chat/fixtures")).reply({available:false}) },
}));
vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => "open",
  useTopic: (name: string) => {
    if (name.startsWith("chat:")) return {value: undefined};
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
  boot = `task-boot-${++boots}`;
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
      refuseUnknown(request);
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

const coordinator = {
  state: "running" as const,
  name: "Codex",
  provider: "codex",
  tabId: 5,
  startedAt: Date.now() - 16 * 60_000,
  canStop: true,
};

const base: WorkerResult = {
  runs: [],
  tasks: [],
  canStart: true,
  canManage: true,
  canSetStatus: true,
  canClear: true,
  approval: "ask",
  canSetApproval: true,
  coordinatorState: coordinator,
};

function task(
  id: number,
  status: TaskItem["status"],
  patch: Partial<TaskItem> = {},
): TaskItem {
  return {
    id,
    title: `Task ${id}`,
    status,
    stored: status,
    note: "",
    setBy: "agent",
    revision: 1,
    runs: [],
    createdAt: Date.now() - id * 60_000,
    updatedAt: Date.now() - id * 60_000,
    ...patch,
  };
}

const sixTasks: TaskItem[] = [
  task(1, "needs_you", {
    title: "Ask the question",
    reason: "question",
    runs: ["rq"],
  }),
  task(2, "in_progress", { title: "Work the part", runs: ["rr"] }),
  task(3, "waiting", {
    title: "Check the report",
    note: "Reported, coordinator checks it",
  }),
  task(4, "planned", { title: "Write the note" }),
  task(5, "done", { title: "Finished work" }),
  task(6, "canceled", { title: "Dropped work" }),
];

const liveRuns = [
  {
    runId: "rq",
    tabName: "tests",
    title: "Ask the question",
    status: "question",
    revision: 1,
    canTakeover: false,
    provider: "codex",
    report: "keep the old format?",
  },
  {
    runId: "rr",
    tabName: "backend",
    title: "Work the part",
    status: "running",
    revision: 2,
    canTakeover: true,
    canReturn: true,
    canStop: true,
    canSend: true,
    tabId: 8,
    provider: "claude",
    artifact: "src/report.md",
    messages: [{ sender: "coordinator", text: "look here" }],
  },
];

async function menus() {
  await new Promise((resolve) => setTimeout(resolve, 150));
  flush();
}

async function openStatus(view: Mounted["view"], title: string) {
  fireEvent.click(
    view.getByRole("button", {
      name: new RegExp(`Status: .*Change status of ${title}`),
    }),
  );
  flush();
  await menus();
  return screen.getByRole("menu");
}

async function pickStatus(name: string | RegExp) {
  await menus();
  fireEvent.click(screen.getByRole("menuitemradio", { name }));
  flush();
}

async function openMore(view: Mounted["view"], name: string) {
  fireEvent.click(view.getByRole("button", { name }));
  flush();
  await menus();
  return screen.getByRole("menu", { name });
}

describe("the task list", () => {
  it("groups tasks by status and folds Finished", async () => {
    const { view } = await mount({
      initial: { ...base, tasks: sixTasks, runs: liveRuns },
    });
    const headings = view
      .getAllByRole("heading", { level: 3 })
      .map((el) => el.querySelector("span")?.textContent?.trim() ?? "");
    expect(headings).toEqual([
      "Needs you",
      "In progress",
      "Planned",
      "Finished",
    ]);
    expect(view.getByText("Question: keep the old format?")).toBeTruthy();
    expect(view.getByText("Reported, coordinator checks it")).toBeTruthy();
    expect(view.queryByText("Finished work")).toBeNull();
    expect(view.queryByText("Dropped work")).toBeNull();
    for (const label of [
      "Needs you. Change status of Ask the question",
      "In progress. Change status of Work the part",
      "Waiting. Change status of Check the report",
      "Planned. Change status of Write the note",
    ]) {
      expect(
        view.getByRole("button", { name: `Status: ${label}` }),
      ).toBeTruthy();
    }
    const icons = view
      .getAllByRole("button", { name: /Change status of/ })
      .map((el) => el.querySelector("[data-status]")?.getAttribute("data-status"));
    expect(new Set(icons).size).toBe(icons.length);
    expect(view.getByText("Ask the question needs you")).toBeTruthy();
    fireEvent.click(view.getByRole("button", { name: "Show" }));
    flush();
    expect(view.getByText("Finished work")).toBeTruthy();
    expect(view.getByText("Dropped work")).toBeTruthy();
    expect(
      view.getByRole("button", {
        name: "Status: Done. Change status of Finished work",
      }),
    ).toBeTruthy();
    expect(
      view.getByRole("button", {
        name: "Status: Canceled. Change status of Dropped work",
      }),
    ).toBeTruthy();
    expect(
      view.getByRole("button", {
        name: "Status: Done. Change status of Finished work",
      }),
    ).toBeTruthy();
    expect(
      view.getByRole("button", {
        name: "Status: Canceled. Change status of Dropped work",
      }),
    ).toBeTruthy();
  });

  it("shows 10 planned tasks of 30 first with Show 20 more, and keeps the same order for 1 and 40 tasks", async () => {
    const one = await mount({
      initial: { ...base, tasks: [task(1, "planned", { title: "Only one" })] },
    });
    const oneHeadings = one.view
      .getAllByRole("heading", { level: 3 })
      .map((el) => el.querySelector("span")?.textContent?.trim() ?? "");
    expect(oneHeadings).toEqual(["Planned"]);
    expect(one.view.getByText("Only one")).toBeTruthy();
    cleanup();

    const forty: TaskItem[] = [
      task(1, "needs_you", { title: "Needs" }),
      task(2, "in_progress", { title: "Working" }),
      task(3, "waiting", { title: "Waiting" }),
    ];
    for (let i = 0; i < 30; i++)
      forty.push(task(10 + i, "planned", { title: `Plan ${10 + i}` }));
    for (let i = 0; i < 6; i++)
      forty.push(task(50 + i, "done", { title: `Old ${50 + i}` }));
    const many = await mount({ initial: { ...base, tasks: forty } });
    const headings = many.view
      .getAllByRole("heading", { level: 3 })
      .map((el) => el.querySelector("span")?.textContent?.trim() ?? "");
    expect(headings).toEqual([
      "Needs you",
      "In progress",
      "Planned",
      "Finished",
    ]);
    expect(many.view.getByText("Plan 10")).toBeTruthy();
    expect(many.view.getByText("Plan 19")).toBeTruthy();
    expect(many.view.queryByText("Plan 20")).toBeNull();
    expect(many.view.getByRole("heading", { name: /Planned/ })?.textContent).toContain(
      "30",
    );
    expect(many.view.queryByText("Old 50")).toBeNull();
    fireEvent.click(many.view.getByRole("button", { name: "Show 20 more" }));
    flush();
    expect(many.view.getByText("Plan 39")).toBeTruthy();
    expect(
      many.view.queryByRole("button", { name: /Show .* more/ }),
    ).toBeNull();
    expect(many.view.queryByText("Old 50")).toBeNull();
  });

  it("shows the empty states without a New task button", async () => {
    const running = await mount({ initial: { ...base, tasks: [] } });
    expect(running.view.queryByRole("button", { name: "New task" })).toBeNull();
    expect(
      running.view.getByText(
        "No tasks yet.",
      ),
    ).toBeTruthy();
    expect(running.view.queryByRole("button", { name: "Open tab" })).toBeNull();
    expect(running.focus).not.toHaveBeenCalled();
    cleanup();
    const idle = await mount({
      initial: {
        runs: [],
        tasks: [],
        canStart: true,
        canManage: true,
        canSetStatus: true,
      },
    });
    expect(
      idle.view.getByText(
        "No tasks yet.",
      ),
    ).toBeTruthy();
    expect(idle.view.queryByRole("button", { name: "New task" })).toBeNull();
  });

  it("shows an old host's runs and finished tasks as rows without a status menu", async () => {
    const { view } = await mount({
      initial: {
        runs: [
          {
            runId: "r1",
            tabName: "old-run",
            title: "Old run",
            status: "running",
            revision: 1,
            canTakeover: false,
          },
        ],
        finished: [
          {
            taskId: "f1",
            tabName: "old-done",
            title: "Old done",
            state: "done",
          },
        ],
        canStart: true,
        canManage: true,
      },
    });
    expect(view.getByText("Old run")).toBeTruthy();
    expect(view.getByText("Old done")).toBeTruthy();
    expect(view.queryByRole("button", { name: /Change status/ })).toBeNull();
    expect(view.queryByRole("menuitemradio")).toBeNull();
  });

  it("speaks only the title that newly needs a person", async () => {
    let tasks = [
      task(1, "needs_you", { title: "First need", reason: "question" }),
    ];
    const { view } = await mount({
      initial: { ...base, tasks },
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks } : { runs: [] },
    });
    expect(view.getByText("First need needs you")).toBeTruthy();
    tasks = [
      ...tasks,
      task(2, "needs_you", { title: "Second need", reason: "question" }),
    ];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settle();
    expect(view.queryByText(/First need needs you/)).toBeNull();
    expect(view.getByText("Second need needs you")).toBeTruthy();
    tasks = [
      task(1, "needs_you", {
        title: "First need",
        note: "more detail",
        reason: "question",
      }),
      task(2, "needs_you", {
        title: "Second need",
        note: "still here",
        reason: "question",
      }),
    ];
    topics.publish({ activationEpoch: 1, revision: 2 });
    await settle();
    expect(view.getByText("Second need needs you")).toBeTruthy();
  });
});

describe("changing a status", () => {
  it("opens a radio menu with all six statuses and sends setTaskStatus with the revision", async () => {
    const current = task(1, "planned", {
      title: "Fix CSV import",
      revision: 7,
    });
    const { view, send } = await mount({
      initial: { ...base, tasks: [current] },
    });
    await openStatus(view, "Fix CSV import");
    const options = screen.getAllByRole("menuitemradio");
    expect(options.map((el) => el.textContent?.trim())).toEqual([
      "Planned",
      "In progress",
      "Waiting",
      "Needs you",
      "Done",
      "Canceled",
    ]);
    expect(
      screen
        .getByRole("menuitemradio", { name: "Planned" })
        .getAttribute("aria-checked"),
    ).toBe("true");
    await pickStatus("Waiting");
    await waitFor(() => expect(kinds(send)).toContain("setTaskStatus"));
    const request = send.mock.calls.find(
      ([r]) => r.kind === "setTaskStatus",
    )![0];
    expect(request).toMatchObject({
      kind: "setTaskStatus",
      task: 1,
      revision: 7,
      status: "waiting",
    });
    expect(request).not.toHaveProperty("stopWorker");
  });

  it("gives the status menu keyboard movement and returns focus on Escape", async () => {
    const { view } = await mount({
      initial: { ...base, tasks: [task(1, "planned", { title: "Fix CSV" })] },
    });
    const trigger = view.getByRole("button", {
      name: "Status: Planned. Change status of Fix CSV",
    });
    trigger.focus();
    fireEvent.click(trigger);
    flush();
    await menus();
    const menu = screen.getByRole("menu");
    await settle();
    fireEvent.keyDown(menu, { key: "ArrowDown" });
    flush();
    expect(document.activeElement?.getAttribute("role")).toBe("menuitemradio");
    fireEvent.keyDown(menu, { key: "Escape" });
    flush();
    await waitFor(() =>
      expect(screen.queryByRole("menu", { name: "Status" })).toBeNull(),
    );
    expect(document.activeElement).toBe(trigger);
  });

  it("asks before canceling a task whose worker runs, puts focus on Back, then stops it", async () => {
    const runningTask = task(1, "in_progress", {
      title: "Fix CSV",
      runs: ["r1"],
      revision: 4,
    });
    const { view, send } = await mount({
      initial: {
        ...base,
        tasks: [runningTask],
        runs: [
          {
            runId: "r1",
            tabName: "backend",
            title: "Fix CSV",
            status: "running",
            revision: 3,
            canTakeover: true,
            canReturn: true,
            canStop: true,
            canSend: true,
            provider: "claude",
          },
        ],
      },
    });
    await openStatus(view, "Fix CSV");
    await pickStatus("Canceled");
    const group = view.getByRole("group", { name: "Confirm cancel task" });
    expect(group.textContent).toContain(
      "Cancel this task and stop backend? Unsaved work may be lost.",
    );
    expect(
      within(group).getByRole("button", { name: "Cancel and stop" }),
    ).toBeTruthy();
    const back = within(group).getByRole("button", { name: "Back" });
    expect(document.activeElement).toBe(back);
    fireEvent.click(back);
    flush();
    expect(
      view.queryByRole("group", { name: "Confirm cancel task" }),
    ).toBeNull();
    expect(kinds(send)).not.toContain("setTaskStatus");

    await openStatus(view, "Fix CSV");
    await pickStatus("Canceled");
    fireEvent.click(view.getByRole("button", { name: "Cancel and stop" }));
    await waitFor(() => expect(kinds(send)).toContain("setTaskStatus"));
    const requests = send.mock.calls.filter(
      ([r]) => r.kind === "setTaskStatus",
    );
    expect(requests).toHaveLength(1);
    expect(requests[0][0]).toMatchObject({
      kind: "setTaskStatus",
      task: 1,
      revision: 4,
      status: "canceled",
      stopWorker: true,
    });
  });

  it("cancels without stopping a worker that is free for the next task", async () => {
    const { view, send } = await mount({
      initial: {
        ...base,
        tasks: [task(1, "waiting", { title: "Reported", runs: ["r1"] })],
        runs: [{ runId: "r1", tabName: "backend", status: "complete", complete: true, free: true, revision: 1,
          canTakeover: true, canStop: true, provider: "claude" }],
      },
    });
    await openStatus(view, "Reported");
    await pickStatus("Canceled");
    await waitFor(() => expect(kinds(send)).toContain("setTaskStatus"));
    expect(send.mock.calls.find(([r]) => r.kind === "setTaskStatus")![0]).not.toHaveProperty("stopWorker");
  });

  it("cancels without asking when no worker runs", async () => {
    const { view, send } = await mount({
      initial: {
        ...base,
        tasks: [task(2, "planned", { title: "Idle task", revision: 2 })],
      },
    });
    await openStatus(view, "Idle task");
    await pickStatus("Canceled");
    await waitFor(() => expect(kinds(send)).toContain("setTaskStatus"));
    expect(
      view.queryByRole("group", { name: "Confirm cancel task" }),
    ).toBeNull();
    expect(
      send.mock.calls.find(([r]) => r.kind === "setTaskStatus")![0],
    ).toMatchObject({ status: "canceled", revision: 2 });
    expect(
      send.mock.calls.find(([r]) => r.kind === "setTaskStatus")![0],
    ).not.toHaveProperty("stopWorker");
  });

  it("marks a worker that waits for its next task as free, only at its last task", async () => {
    const run = {
      runId: "r2",
      tabName: "backend",
      status: "complete",
      complete: true,
      free: true,
      revision: 1,
      canTakeover: true,
      provider: "claude",
    };
    const { view } = await mount({
      initial: {
        ...base,
        tasks: [
          task(1, "waiting", { title: "Earlier", runs: ["r1"] }),
          task(2, "waiting", { title: "Present", runs: ["r2"] }),
        ],
        runs: [run],
      },
    });
    expect(view.getAllByText(/ · finished/)).toHaveLength(1);
    expect(view.getByText(/ · finished/).closest("article")?.textContent).toContain(
      "Present",
    );
  });

  it("explains a taken-over worker and leaves its terminal open", async () => {
    const current = task(1, "in_progress", {
      title: "My worker",
      runs: ["r1"],
      revision: 3,
    });
    const { view, send } = await mount({
      initial: {
        ...base,
        tasks: [current],
        runs: [
          {
            runId: "r1",
            tabName: "backend",
            status: "running",
            revision: 1,
            canTakeover: false,
            canStop: false,
            canSend: false,
            provider: "claude",
          },
        ],
      },
    });
    await openStatus(view, "My worker");
    await pickStatus("Canceled");
    const group = view.getByRole("group", { name: "Confirm cancel task" });
    expect(group.textContent).toContain("terminal stays open");
    fireEvent.click(within(group).getByRole("button", { name: "Cancel task" }));
    await waitFor(() => expect(kinds(send)).toContain("setTaskStatus"));
    const request = send.mock.calls.find(
      ([r]) => r.kind === "setTaskStatus",
    )![0];
    expect(request).toMatchObject({ status: "canceled" });
    expect(request).not.toHaveProperty("stopWorker");
  });

  it("turns Canceled off with a reason without the Stop permission", async () => {
    const current = task(1, "in_progress", {
      title: "Protected worker",
      runs: ["r1"],
    });
    const { view } = await mount({
      initial: {
        ...base,
        tasks: [current],
        runs: [
          {
            runId: "r1",
            tabName: "backend",
            status: "running",
            revision: 1,
            canTakeover: false,
            canStop: false,
            canSend: true,
            provider: "claude",
          },
        ],
      },
    });
    await openStatus(view, "Protected worker");
    await menus();
    const canceled = screen.getByRole("menuitemradio", { name: /Canceled/ });
    expect(canceled.getAttribute("aria-disabled")).toBe("true");
    expect(canceled.textContent).toContain("Stop permission needed");
  });

  it("keeps Stop worker in the menu after a task is marked Done with a live worker", async () => {
    const done = task(1, "done", { title: "Checked task", runs: ["r1"] });
    const { view } = await mount({
      initial: {
        ...base,
        tasks: [done],
        runs: [
          {
            runId: "r1",
            tabName: "backend",
            title: "Checked task",
            status: "running",
            revision: 1,
            canTakeover: false,
            canStop: true,
            provider: "claude",
          },
        ],
      },
    });
    fireEvent.click(view.getByRole("button", { name: "Show" }));
    flush();
    await openMore(view, "More: Checked task");
    expect(screen.getByRole("menuitem", { name: "Stop worker" })).toBeTruthy();
  });

  it("says the task changed meanwhile on stale_context and lists again", async () => {
    const current = task(1, "planned", { title: "Race task", revision: 1 });
    const { view, send } = await mount({
      initial: { ...base, tasks: [current] },
      handle: (request) =>
        request.kind === "list"
          ? { ...base, tasks: [current] }
          : request.kind === "setTaskStatus"
            ? Promise.reject(new Error("stale_context"))
            : { runs: [] },
    });
    await openStatus(view, "Race task");
    await pickStatus("Done");
    await waitFor(() =>
      expect(view.getByRole("alert").textContent).toContain(
        "This task changed meanwhile. Choose again.",
      ),
    );
    const lists = send.mock.calls.filter(([r]) => r.kind === "list");
    expect(lists.length).toBeGreaterThan(1);
  });

  it("lets a person choose Needs you without a note", async () => {
    const current = task(1, "planned", {
      title: "Ask later",
      note: "",
      revision: 3,
    });
    const { view, send } = await mount({
      initial: { ...base, tasks: [current] },
    });
    await openStatus(view, "Ask later");
    await pickStatus("Needs you");
    await waitFor(() => expect(kinds(send)).toContain("setTaskStatus"));
    const request = send.mock.calls.find(
      ([r]) => r.kind === "setTaskStatus",
    )![0];
    expect(request).toMatchObject({
      kind: "setTaskStatus",
      task: 1,
      revision: 3,
      status: "needs_you",
    });
    expect(request).not.toHaveProperty("note");
    expect(request).not.toHaveProperty("stopWorker");
  });
});

describe("rows, menus and text", () => {
  it("does not move a row or close its menu while the host changes it, and keeps focus", async () => {
    let tasks = [
      task(1, "in_progress", { title: "First", runs: ["r1"] }),
      task(2, "in_progress", { title: "Second", runs: ["r2"] }),
    ];
    const { view } = await mount({
      initial: { ...base, tasks, runs: [{ ...liveRuns[1], runId: "r1" }] },
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks, runs: [{ ...liveRuns[1], runId: "r1" }] } : { runs: [] },
    });
    const first = view.getByText("First");
    const second = view.getByText("Second");
    const row = first.closest("article")!;
    expect(
      first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();

    await openStatus(view, "First");
    tasks = [
      task(1, "waiting", {
        title: "First",
        runs: ["r1"],
        updatedAt: Date.now(),
      }),
      task(2, "in_progress", { title: "Second", runs: ["r2"] }),
    ];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settle();
    await waitFor(() => expect(view.getByText("First")).toBeTruthy());
    // The row keeps its node and place while the menu is open.
    expect(view.getByText("First").closest("article")).toBe(row);
    expect(
      view
        .getByText("First")
        .compareDocumentPosition(view.getByText("Second")) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    // Text updates in place: the status label changed under the open menu.
    expect(
      view.getByRole("button", {
        name: "Status: Waiting. Change status of First",
      }),
    ).toBeTruthy();
    // The menu stays open.
    expect(screen.getByRole("menu")).toBeTruthy();
    fireEvent.keyDown(screen.getByRole("menu"), {
      key: "Escape",
    });
    flush();
    const statusButton = view.getByRole("button", {
      name: "Status: Waiting. Change status of First",
    });
    statusButton.focus();
    topics.publish({ activationEpoch: 1, revision: 2 });
    await settle();
    expect(document.activeElement).toBe(statusButton);
    statusButton.blur();
    flush();
    await settle();
    // After the focus leaves the list the new order applies.
    await waitFor(() =>
      expect(
        view
          .getByText("First")
          .compareDocumentPosition(view.getByText("Second")) &
          Node.DOCUMENT_POSITION_PRECEDING,
      ).toBeTruthy(),
    );
  });

  const expectSecondUnderNeedsYou = async (view: Mounted["view"]) => {
    await waitFor(() => {
      const heading = view.getByRole("heading", { name: /Needs you/ });
      const second = view.getByText("Second");
      expect(
        heading.compareDocumentPosition(second) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();
    });
  };

  it("drops the order lock when a row with an open status menu closes and leaves the list", async () => {
    let tasks = [
      task(1, "in_progress", { title: "First" }),
      task(2, "in_progress", { title: "Second" }),
    ];
    const { view } = await mount({
      initial: { ...base, tasks },
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks } : { runs: [] },
    });
    await openStatus(view, "First");
    fireEvent.focusOut(
      view.getByRole("button", { name: /Change status of First/ }),
    );
    flush();
    tasks = [
      task(1, "done", { title: "First" }),
      task(2, "waiting", { title: "Second" }),
    ];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settle();
    await waitFor(() => expect(view.queryByText("First")).toBeNull());
    await expectSecondUnderNeedsYou(view);
  });

  it("drops the order lock when a row with an open cancel question leaves the list", async () => {
    let tasks = [
      task(1, "in_progress", { title: "First", runs: ["r1"] }),
      task(2, "in_progress", { title: "Second" }),
    ];
    let runs = [
      {
        runId: "r1",
        tabName: "backend",
        title: "First",
        status: "running",
        revision: 1,
        canTakeover: false,
        canStop: true,
        canSend: true,
        provider: "claude",
      },
    ];
    const { view } = await mount({
      initial: { ...base, tasks, runs },
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks, runs } : { runs },
    });
    await openStatus(view, "First");
    await pickStatus("Canceled");
    expect(
      view.getByRole("group", { name: "Confirm cancel task" }),
    ).toBeTruthy();
    (document.activeElement as HTMLElement | null)?.blur();
    flush();
    tasks = [
      task(1, "done", { title: "First", runs: ["r1"] }),
      task(2, "waiting", { title: "Second" }),
    ];
    runs = [];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settle();
    await expectSecondUnderNeedsYou(view);
  });

  it("keeps no order lock after the panel closes and opens again", async () => {
    const [open, setOpen] = createSignal(true);
    let tasks = [
      task(1, "in_progress", { title: "First" }),
      task(2, "in_progress", { title: "Second" }),
    ];
    const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
      async (request) =>
        request.kind === "list" ? { ...base, tasks } : { runs: [] },
    );
    const view = render(() => (
      <Show when={open()}>
        <WorkerPanel
          spaceId="A"
          name="A"
          activationEpoch={1}
          bootId={boot}
          send={send}
          focus={vi.fn()}
          close={vi.fn()}
        />
      </Show>
    ));
    flush();
    await settle();
    await openStatus(view, "First");
    setOpen(false);
    flush();
    tasks = [
      task(1, "done", { title: "First" }),
      task(2, "waiting", { title: "Second" }),
    ];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settle();
    setOpen(true);
    flush();
    await settle();
    await expectSecondUnderNeedsYou(view);
  });

  it("keeps no order lock when the row's Space changes", async () => {
    const [space, setSpace] = createSignal("A");
    const tasksA = [
      task(1, "in_progress", { title: "First" }),
      task(2, "in_progress", { title: "Second" }),
    ];
    const tasksB = [
      task(1, "in_progress", { title: "Third" }),
      task(2, "waiting", { title: "Second" }),
    ];
    const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
      async (request) =>
        request.kind === "list"
          ? { ...base, tasks: request.spaceId === "A" ? tasksA : tasksB }
          : { runs: [] },
    );
    const view = render(() => (
      <WorkerPanel
        spaceId={space()}
        name={space()}
        activationEpoch={1}
        bootId={boot}
        send={send}
        focus={vi.fn()}
        close={vi.fn()}
      />
    ));
    flush();
    await settle();
    await openStatus(view, "First");
    setSpace("B");
    flush();
    await settle();
    await waitFor(() => expect(view.getByText("Third")).toBeTruthy());
    await expectSecondUnderNeedsYou(view);
  });

  it("shows titles and notes from an agent as plain text", async () => {
    const current = task(1, "needs_you", {
      title: "<b>Fix</b> the CSV",
      note: 'See <a href="https://example.test">this</a> and <script>x</script>',
      reason: "question",
      runs: ["rq"],
    });
    const { view } = await mount({
      initial: {
        ...base,
        tasks: [current],
        runs: [
          {
            runId: "rq",
            tabName: "tests",
            status: "question",
            revision: 1,
            canTakeover: false,
            report: "<b>which format?</b>",
          },
        ],
      },
    });
    const row = view.getByText("<b>Fix</b> the CSV").closest("article")!;
    expect(row.textContent).toContain("<b>Fix</b> the CSV");
    expect(row.textContent).toContain("Question: <b>which format?</b>");
    expect(row.querySelector("b")).toBeNull();
    expect(row.querySelector("a")).toBeNull();
    expect(view.queryByRole("link")).toBeNull();
    expect(row.querySelector("script")).toBeNull();
  });

  it("shows the status as text and no menu without the Assign right", async () => {
    const { view } = await mount({
      initial: {
        ...base,
        canSetStatus: false,
        canStart: false,
        canManage: false,
        tasks: [task(1, "planned", { title: "Read only" })],
      },
    });
    expect(view.queryByRole("button", { name: /Change status/ })).toBeNull();
    const row = view.getByText("Read only").closest("article")!;
    expect(within(row).getByText("Planned")).toBeTruthy();
    expect(within(row).queryByRole("button", { name: /More:/ })).toBeNull();
  });

  it("reaches every moved action from the row menu or the opened row", async () => {
    const current = task(1, "in_progress", {
      title: "Fix CSV",
      runs: ["r1"],
      revision: 2,
    });
    const onOpenFile = vi.fn();
    const run = {
      runId: "r1",
      tabName: "backend",
      title: "Fix CSV",
      status: "running",
      revision: 3,
      canTakeover: true,
      canReturn: true,
      canStop: true,
      canSend: true,
      tabId: 8,
      provider: "claude",
      artifact: "src/report.md",
      messages: [{ sender: "coordinator", text: "look here" }],
    };
    const listReply = { ...base, tasks: [current], runs: [run] };
    const { view, send, focus } = await mount({
      initial: listReply,
      props: { onOpenFile },
      handle: (request) =>
        request.kind === "resolveArtifact"
          ? { path: "/space/src/report.md" }
          : listReply,
    });
    await openMore(view, "More: Fix CSV");
    expect(screen.getByRole("menuitem", { name: "Open tab" })).toBeTruthy();
    expect(screen.getByRole("menuitem", { name: "Stop worker" })).toBeTruthy();
    expect(screen.getByRole("menuitem", { name: "Take over" })).toBeTruthy();
    expect(
      screen.getByRole("menuitem", { name: "Return to coordinator" }),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("menuitem", { name: "Open tab" }));
    expect(focus).toHaveBeenCalledWith(8);
    flush();
    await openMore(view, "More: Fix CSV");
    fireEvent.click(screen.getByRole("menuitem", { name: "Stop worker" }));
    flush();
    expect(
      view.getByRole("group", { name: "Confirm stop backend" }),
    ).toBeTruthy();
    fireEvent.click(view.getByRole("button", { name: "Cancel" }));
    flush();

    fireEvent.click(view.getByText("Fix CSV").closest("button")!);
    flush();
    expect(view.getByRole("button", { name: "Open file" })).toBeTruthy();
    fireEvent.click(view.getByRole("button", { name: "Open file" }));
    await waitFor(() =>
      expect(onOpenFile).toHaveBeenCalledWith("/space/src/report.md"),
    );
    expect(send.mock.calls.map(([r]) => r)).toContainEqual({
      kind: "resolveArtifact",
      spaceId: "A",
      activationEpoch: 1,
      bootId: boot,
      runId: "r1",
      revision: 3,
      artifact: "src/report.md",
    });
    expect(view.getByText(/look here/)).toBeTruthy();
    expect(view.getByRole("group", { name: "Inbox for backend" })).toBeTruthy();
    await openMore(view, "More: Fix CSV");
    fireEvent.click(screen.getByRole("menuitem", { name: "Take over" }));
    await waitFor(() => expect(kinds(send)).toContain("takeover"));
    await settle();
    await openMore(view, "More: Fix CSV");
    fireEvent.click(screen.getByRole("menuitem", { name: "Return to coordinator" }));
    await waitFor(() => expect(kinds(send)).toContain("returnRun"));
  });

  it.each([true, false])(
    "closes the panel for a file or tab only when it covers them: %s",
    async (barInPanel) => {
      const close = vi.fn();
      const onOpenFile = vi.fn();
      const listReply = {
        ...base,
        tasks: [task(1, "in_progress", { title: "Fix CSV", runs: ["r1"] })],
        runs: [
          {
            runId: "r1",
            tabName: "backend",
            title: "Fix CSV",
            status: "running",
            revision: 3,
            canTakeover: false,
            tabId: 8,
            artifact: "a.md",
          },
        ],
      };
      const { view, focus } = await mount({
        initial: listReply,
        props: { onOpenFile, close, barInPanel },
        handle: (request) =>
          request.kind === "resolveArtifact"
            ? { path: "/space/a.md" }
            : listReply,
      });
      fireEvent.click(view.getByText("Fix CSV").closest("button")!);
      flush();
      fireEvent.click(view.getByRole("button", { name: "Open file" }));
      await waitFor(() =>
        expect(onOpenFile).toHaveBeenCalledWith("/space/a.md"),
      );
      expect(close).toHaveBeenCalledTimes(barInPanel ? 1 : 0);
      const row = view.getByText("Fix CSV").closest("article")!;
      fireEvent.click(within(row).getByRole("button", { name: "Open tab" }));
      expect(focus).toHaveBeenCalledWith(8);
      expect(close).toHaveBeenCalledTimes(barInPanel ? 2 : 0);
    },
  );

  it("says so when a reported file cannot be opened", async () => {
    const onOpenFile = vi.fn();
    const listReply = {
      ...base,
      tasks: [task(1, "in_progress", { title: "Fix CSV", runs: ["r1"] })],
      runs: [
        {
          runId: "r1",
          tabName: "backend",
          title: "Fix CSV",
          status: "running",
          revision: 3,
          canTakeover: false,
          artifact: "src/gone.md",
        },
      ],
    };
    let refusal: unknown;
    const { view } = await mount({
      initial: listReply,
      props: { onOpenFile },
      handle: (request) => {
        if (request.kind === "resolveArtifact") throw refusal;
        return listReply;
      },
    });
    fireEvent.click(view.getByText("Fix CSV").closest("button")!);
    flush();
    for (const reason of [
      "not_found",
      "permission_denied",
      "permission denied",
    ]) {
      refusal = { code: "forbidden", message: reason };
      fireEvent.click(view.getByRole("button", { name: "Open file" }));
      await waitFor(() =>
        expect(view.getByRole("alert").textContent).toBe(
          "This file cannot be opened. It was moved or deleted, or it is not in this Space.",
        ),
      );
      await settle();
      refusal = { code: "forbidden", message: "stale_context" };
      fireEvent.click(view.getByRole("button", { name: "Open file" }));
      await waitFor(() =>
        expect(view.getByRole("alert").textContent).toBe(
          "This task changed meanwhile. Choose again.",
        ),
      );
      await settle();
    }
    expect(onOpenFile).not.toHaveBeenCalled();
  });

  it("keeps a waiting brief to one Copy prompt until the row is opened", async () => {
    const current = task(1, "needs_you", {
      title: "Paste task",
      runs: ["rp"],
      reason: "brief",
    });
    const { view, send } = await mount({
      initial: {
        ...base,
        tasks: [current],
        runs: [
          {
            runId: "rp",
            tabName: "waiting",
            title: "Paste task",
            status: "waiting_paste",
            revision: 1,
            canTakeover: false,
            canSend: true,
            brief: "Do the thing",
            pasteState: "typed",
            provider: "claude",
            tabId: 9,
          },
        ],
      },
    });
    await settle();
    expect(view.queryByText("Do the thing")).toBeNull();
    expect(view.getByRole("button", { name: "Copy prompt and open tab" })).toBeTruthy();
    fireEvent.click(view.getByText("Paste task").closest("button")!);
    flush();
    expect(view.getByText("Do the thing")).toBeTruthy();
    expect(
      view.getAllByRole("button", { name: "Copy & open tab" }),
    ).toHaveLength(1);
    expect(view.queryByRole("button", { name: "Copy" })).toBeNull();
    const row = view.getByText("Do the thing").closest("article")!;
    expect(within(row).queryByRole("button", { name: "Open tab" })).toBeNull();
    expect(
      within(row).queryByRole("button", { name: /pasted|sent/ }),
    ).toBeNull();
    expect(kinds(send)).not.toContain("dismissBrief");
  });

  const talk = async (run: Partial<Run>, title = "Talk") => {
    const full: Run = {
      runId: "rt",
      tabName: "helper",
      title,
      status: "running",
      revision: 1,
      canTakeover: false,
      canStop: true,
      canSend: true,
      provider: "claude",
      tabId: 9,
      ...run,
    };
    const asks = full.status === "question";
    return mount({
      initial: {
        ...base,
        tasks: [
          task(1, asks ? "needs_you" : "in_progress", {
            title,
            runs: ["rt"],
            ...(asks ? { reason: "question" as const } : {}),
          }),
        ],
        runs: [full],
      },
    });
  };
  it("opens the current blocked tab without copying or sending", async () => {
    const { view, focus, send } = await talk({
      status: "waiting_paste",
      brief: "Check output",
      pasteState: "question",
      wait: { reason: "trust", source: "prompt", observedAt: 123 },
    });
    await settle();
    const row = view.getByText("Possible trust prompt").closest("article");
    if (!row) throw new Error("Missing task row");
    const before = kinds(send);
    fireEvent.click(within(row).getByRole("button", { name: "Open tab" }));
    expect(focus).toHaveBeenCalledWith(9);
    expect(kinds(send)).toEqual(before);
  });

  it("omits a blocked start when the viewer cannot assign", async () => {
    const { view } = await talk({
      status: "waiting_paste",
      canSend: false,
      wait: { reason: "trust", source: "prompt", observedAt: 123 },
    });
    await settle();
    expect(view.queryByText("Possible trust prompt")).toBeNull();
  });

  const more = async (name = "More: Talk") => {
    fireEvent.click(screen.getByRole("button", { name }));
    await menus();
  };

  it("asks for a message only after a question or from the menu", async () => {
    const quiet = await talk({});
    fireEvent.click(quiet.view.getByRole("button", { name: /^Talk/ }));
    flush();
    expect(quiet.view.queryByRole("form")).toBeNull();
    await more();
    fireEvent.click(screen.getByRole("menuitem", { name: "Message" }));
    flush();
    expect(quiet.view.getAllByRole("textbox")).toHaveLength(1);
    fireEvent.input(quiet.view.getByRole("textbox"), {
      target: { value: "Use the blue one" },
    });
    flush();
    fireEvent.submit(quiet.view.getByRole("form"));
    await waitFor(() => expect(kinds(quiet.send)).toContain("sendMessage"));
    await waitFor(() => expect(quiet.view.queryByRole("form")).toBeNull());
    cleanup();

    const asked = await talk({ status: "question", report: "Which one?" });
    expect(asked.view.getByText("Question: Which one?")).toBeTruthy();
    expect(asked.view.getAllByRole("textbox")).toHaveLength(1);
    expect(asked.view.getByRole("button", { name: "Send" })).toBeTruthy();
  });

  it("never offers a message to Freebuff: its question leads to its tab", async () => {
    const freebuff = { provider: "freebuff", byHand: true };
    const asked = await talk({
      ...freebuff,
      status: "question",
      report: "Which one?",
    });
    expect(asked.view.queryByRole("form")).toBeNull();
    const row = asked.view
      .getByText("Question: Which one?")
      .closest("article")!;
    fireEvent.click(within(row).getByRole("button", { name: "Open tab" }));
    expect(asked.focus).toHaveBeenCalledWith(9);
    await more();
    expect(screen.queryByRole("menuitem", { name: "Message" })).toBeNull();
    cleanup();

    const running = await talk({ ...freebuff, brief: "Do the thing" });
    expect(running.view.queryByText("Do the thing")).toBeNull();
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText }, userAgent: "" });
    try {
      await more();
      fireEvent.click(
        screen.getByRole("menuitem", { name: "Copy & open tab" }),
      );
      await waitFor(() => expect(running.focus).toHaveBeenCalledWith(9));
      expect(writeText).toHaveBeenCalledWith("Do the thing");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("names the tab to paste in, once", async () => {
    const { view } = await mount({
      initial: {
        ...base,
        tasks: [
          task(1, "needs_you", {
            title: "Paste task",
            runs: ["rp"],
            reason: "brief",
          }),
        ],
        runs: [
          {
            runId: "rp",
            tabName: "helper",
            title: "Paste task",
            status: "waiting_paste",
            revision: 1,
            canTakeover: false,
            canSend: true,
            brief: "Do the thing",
            provider: "freebuff",
          },
        ],
      },
    });
    await settle();
    expect(
      view.getAllByText(/^Copy the task, then .* and Enter in "helper"\.$/),
    ).toHaveLength(1);
  });

  it("continues with a new worker on the same task from the row menu", async () => {
    const done = task(4, "done", { title: "Fix CSV", runs: ["r1"] });
    const { view, send } = await mount({
      initial: {
        ...base,
        tasks: [done],
        runs: [
          {
            runId: "r1",
            tabName: "backend",
            title: "Fix CSV",
            status: "done",
            revision: 2,
            canTakeover: false,
            canSend: true,
            provider: "claude",
            model: "opus",
            role: "reviewer",
            ...DISPLAY_FIELDS,
          },
        ],
      },
      handle: (request) =>
        request.kind === "list"
          ? {
              ...base,
              tasks: [done],
              runs: [
                {
                  runId: "r1",
                  tabName: "backend",
                  title: "Fix CSV",
                  status: "done",
                  revision: 2,
                  canTakeover: false,
                  canSend: true,
                  provider: "claude",
                  model: "opus",
                  role: "reviewer",
                  ...DISPLAY_FIELDS,
                },
              ],
            }
          : request.kind === "reserve"
            ? {
                runs: [],
                approvalId: "ticket",
                members: request.members.map((m) => ({
                  ...m,
                  ...DISPLAY_FIELDS,
                })),
              }
            : { runs: [] },
    });
    fireEvent.click(view.getByRole("button", { name: "Show" }));
    flush();
    fireEvent.click(view.getByRole("button", { name: "More: Fix CSV" }));
    flush();
    await menus();
    fireEvent.click(
      screen.getByRole("menuitem", {
        name: "Continue with a new worker",
      }),
    );
    flush();
    const box = view.getByRole("group", { name: "Continue" });
    expect(box.closest("article")!.dataset.taskId).toBe("4");
    expect(
      within(box).getByText("Fix CSV · backend · Claude · opus · reviewer"),
    ).toBeTruthy();
    fireEvent.input(view.getByLabelText("What should it do next?"), {
      target: { value: "Do it again" },
    });
    flush();
    fireEvent.click(
      within(view.getByRole("group", { name: "Continue" })).getByRole(
        "button",
        { name: "Start" },
      ),
    );
    await waitFor(() => expect(kinds(send)).toContain("reserve"));
    expect(
      send.mock.calls.find(([r]) => r.kind === "reserve")![0],
    ).toMatchObject({
      kind: "reserve",
      members: [
        {
          provider: "claude",
          model: "opus",
          role: "reviewer",
          title: "Fix CSV",
          origin: "r1",
          task: 4,
          brief: "Do it again",
        },
      ],
    });
    await waitFor(() => expect(kinds(send)).toContain("approve"));
    for (const kind of ["reserve", "approve"]) {
      const request = send.mock.calls.find(([r]) => r.kind === kind)![0];
      for (const member of (request as { members: object[] }).members)
        expect(
          Object.keys(member).filter((key) => !HOST_KEYS.includes(key)),
        ).toEqual([]);
    }
  });

  it("keeps the box and its text when the task closes or a worker starts on it", async () => {
    let tasks = [task(1, "waiting", { title: "Fix CSV", runs: ["r1"] })];
    let runs: WorkerResult["runs"] = [];
    const { view } = await mount({
      initial: base,
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks, runs } : undefined,
    });
    await openMore(view, "More: Fix CSV");
    fireEvent.click(
      screen.getByRole("menuitem", { name: "Continue with a new worker" }),
    );
    flush();
    const field = view.getByLabelText(
      "What should it do next?",
    ) as HTMLTextAreaElement;
    fireEvent.input(field, { target: { value: "Half" } });
    tasks = [task(1, "done", { title: "Fix CSV", runs: ["r1"] })];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settle();
    expect(field.isConnected).toBe(true);
    expect(field.value).toBe("Half");
    runs = [
      {
        runId: "r1",
        tabName: "backend",
        status: "running",
        revision: 1,
        canTakeover: false,
      },
    ];
    topics.publish({ activationEpoch: 1, revision: 2 });
    await settle();
    const box = within(view.getByRole("group", { name: "Continue" }));
    expect(
      (box.getByRole("button", { name: "Start" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("keeps Stop worker for a completed or failed worker that still holds a slot", async () => {
    for (const state of ["complete", "failed"]) {
      const working = task(1, "in_progress", {
        title: "Done worker",
        runs: ["r1"],
      });
      const runs = [
        {
          runId: "r1",
          tabName: "backend",
          title: "Done worker",
          status: state,
          revision: 1,
          canTakeover: false,
          canStop: true,
          canSend: false,
          provider: "claude",
        },
      ];
      const { view } = await mount({
        initial: { ...base, tasks: [working], runs },
        handle: (request) =>
          request.kind === "list"
            ? { ...base, tasks: [working], runs }
            : { runs },
      });
      await openMore(view, "More: Done worker");
      const stop = screen.getByRole("menuitem", { name: "Stop worker" });
      fireEvent.click(stop);
      flush();
      expect(
        view.getByRole("group", { name: "Confirm stop backend" }),
      ).toBeTruthy();
      cleanup();
    }
  });

  it("shows the finished run's agent, worker, end time, report, file and continue details", async () => {
    const now = Date.now();
    const endedTask = task(1, "waiting", { title: "Fix CSV", runs: ["r1"] });
    const finished = [
      {
        taskId: "r1",
        title: "Fix CSV",
        tabName: "backend",
        provider: "claude",
        model: "opus",
        role: "reviewer",
        state: "done",
        report: "Checked the rows.",
        artifact: "src/report.md",
        startedAt: now - 10 * 60_000,
        endedAt: now - 4 * 60_000,
      },
    ];
    const onOpenFile = vi.fn();
    const listReply = { ...base, tasks: [endedTask], runs: [], finished };
    const { view, send } = await mount({
      initial: listReply,
      handle: (request) =>
        request.kind === "list"
          ? listReply
          : request.kind === "reserve"
            ? { runs: [], approvalId: "ticket" }
            : request.kind === "resolveArtifact"
              ? { path: "/space/src/report.md" }
              : { runs: [] },
      props: { onOpenFile },
    });
    const row = view.getByText("Fix CSV").closest("article")!;
    expect(view.queryByText("src/report.md")).toBeNull();
    fireEvent.click(view.getByText("Fix CSV").closest("button")!);
    flush();
    expect(row.textContent).toContain("backend");
    expect(row.textContent).toContain("Claude");
    expect(row.textContent).toContain("4 min ago");
    expect(row.textContent).not.toContain("nobody yet");
    expect(view.getByText("Checked the rows.")).toBeTruthy();
    expect(view.getByText("src/report.md")).toBeTruthy();
    expect(view.queryByRole("button", { name: "View result" })).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Open file" }));
    await waitFor(() =>
      expect(onOpenFile).toHaveBeenCalledWith("/space/src/report.md"),
    );
    expect(send.mock.calls.map(([r]) => r)).toContainEqual({
      kind: "resolveArtifact",
      spaceId: "A",
      activationEpoch: 1,
      bootId: boot,
      runId: "r1",
      revision: 0,
      artifact: "src/report.md",
    });
    await openMore(view, "More: Fix CSV");
    fireEvent.click(
      screen.getByRole("menuitem", { name: "Continue with a new worker" }),
    );
    flush();
    fireEvent.input(view.getByLabelText("What should it do next?"), {
      target: { value: "Again" },
    });
    flush();
    fireEvent.click(
      within(view.getByRole("group", { name: "Continue" })).getByRole(
        "button",
        { name: "Start" },
      ),
    );
    await waitFor(() => expect(kinds(send)).toContain("reserve"));
    expect(
      send.mock.calls.find(([r]) => r.kind === "reserve")![0],
    ).toMatchObject({
      kind: "reserve",
      members: [
        {
          provider: "claude",
          model: "opus",
          role: "reviewer",
          title: "Fix CSV",
          tabName: "backend",
          origin: "r1",
          task: 1,
          brief: "Again",
        },
      ],
    });
  });
});

describe("task review identity", () => {
  it("keeps the task through reserve, the review digest and approve", async () => {
    const shown = [
      {
        provider: "claude",
        tabName: "backend",
        brief: "Do the part",
        task: 4,
      },
    ];
    const requests: WorkerRequest[] = [];
    const outcome = await approveGroup({
      send: async (request) => {
        requests.push(request);
        if (request.kind === "claimProposals")
          return { runs: [], members: shown };
        if (request.kind === "reserve")
          return { runs: [], approvalId: "ticket", members: shown };
        return { runs: [] };
      },
      scope: { spaceId: "A", activationEpoch: 1, bootId: "b" },
      ids: ["p1"],
      shown: shown as never,
      requestId: "req-1",
      allow: false,
      isCurrent: () => true,
      onDraft: () => {},
      withdraw: () => {},
    });
    expect(outcome.outcome).toBe("approved");
    expect(requests.find((r) => r.kind === "reserve")).toMatchObject({
      members: [{ task: 4 }],
    });
    expect(requests.find((r) => r.kind === "approve")).toMatchObject({
      members: [{ task: 4 }],
    });
    expect(sameReview(shown as never, [{ ...shown[0], task: 5 }])).toBe(false);
    expect(sameReview(shown as never, shown as never)).toBe(true);
  });
});

describe("error words", () => {
  it("gives a plain sentence for each code and never a raw code", () => {
    for (const code of [
      "worker_running",
      "queue_full",
      "invalid_params",
      "note_required",
      "task_closed",
      "rate_limited",
      "permission_denied",
      "stale_context",
      "launch_failed",
    ]) {
      const text = errorText(new Error(code));
      expect(text).not.toContain(code);
      expect(text.endsWith(".")).toBe(true);
    }
    expect(errorText(new Error("stale_context"))).toBe(
      "This task changed meanwhile. Choose again.",
    );
    expect(errorText(new Error("launch_failed"))).toBe(
      "The task did not start. Open the task in Agents and try again.",
    );
    expect(
      errorText({ code: "worker_running", message: "worker_running" }),
    ).toBe("A worker is still running on this task. Stop the worker first.");
    expect(errorText(new Error("some_new_code"))).toBe(
      "That did not work. Try again.",
    );
    expect(errorText({ code: "some_new_code", message: "detail" })).toBe(
      "That did not work. Try again.",
    );
    expect(errorText(new Error("No proposals returned"))).toBe(
      "Those workers no longer wait for an answer. Check the list again.",
    );
  });
});

async function settleFake() {
  for (let i = 0; i < 6; i++) {
    await Promise.resolve();
    flush();
  }
}

async function mountFake(options: {
  initial: WorkerResult;
  handle?: Handle;
  props?: Partial<WorkerPanelProps>;
}) {
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
    async (request) => {
      refuseUnknown(request);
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
  await settleFake();
  return { view, send, focus };
}

const rowOrder = (view: Mounted["view"]) =>
  [...view.container.querySelectorAll("article[data-task-id]")].map((el) =>
    el.getAttribute("data-task-id"),
  );

describe("stillness and the focus clock", () => {
  it("adds a new task at once at its place while a row has the focus, without moving existing rows", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let tasks = [
      task(1, "in_progress", { title: "First" }),
      task(2, "planned", { title: "Second" }),
    ];
    const { view } = await mountFake({
      initial: { ...base, tasks },
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks } : { runs: [] },
    });
    const focused = view.getByRole("button", {
      name: "Status: In progress. Change status of First",
    });
    focused.focus();
    flush();
    expect(document.activeElement).toBe(focused);
    const firstRow = view.getByText("First").closest("article");
    const secondRow = view.getByText("Second").closest("article");
    expect(rowOrder(view)).toEqual(["1", "2"]);

    tasks = [
      ...tasks,
      task(3, "needs_you", { title: "New need" }),
      task(4, "in_progress", { title: "New work" }),
    ];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settleFake();

    expect(view.getByText("New need")).toBeTruthy();
    expect(view.getByText("New work")).toBeTruthy();
    expect(rowOrder(view)).toEqual(["3", "1", "4", "2"]);
    expect(view.getByRole("heading", { name: /Needs you/ })).toBeTruthy();
    expect(view.getByText("First").closest("article")).toBe(firstRow);
    expect(view.getByText("Second").closest("article")).toBe(secondRow);
    expect(document.activeElement).toBe(focused);
  });

  it("adds a new task at once while a status menu is open and keeps the menu open", async () => {
    let tasks = [task(1, "in_progress", { title: "First" })];
    const { view } = await mount({
      initial: { ...base, tasks },
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks } : { runs: [] },
    });
    const menu = await openStatus(view, "First");
    const firstRow = view.getByText("First").closest("article");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    tasks = [...tasks, task(2, "planned", { title: "New plan" })];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settleFake();

    expect(view.getByText("New plan")).toBeTruthy();
    expect(rowOrder(view)).toEqual(["1", "2"]);
    expect(view.getByText("First").closest("article")).toBe(firstRow);
    expect(screen.getByRole("menu")).toBe(menu);
    expect(screen.getByRole("menu").isConnected).toBe(true);
  });

  it("changes the group after five seconds without interaction and keeps the focused row node and focus", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let tasks = [
      task(1, "in_progress", { title: "First" }),
      task(2, "in_progress", { title: "Second" }),
    ];
    const { view } = await mountFake({
      initial: { ...base, tasks },
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks, runs: [liveRuns[1]] } : { runs: [] },
    });
    const focused = view.getByRole("button", {
      name: "Status: In progress. Change status of First",
    });
    focused.focus();
    flush();
    const row = view.getByText("First").closest("article")!;
    tasks = [
      task(1, "waiting", { title: "First", runs: ["rr"] }),
      task(2, "in_progress", { title: "Second" }),
    ];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settleFake();
    expect(within(row).getByText("Review task")).toBeTruthy();
    expect(rowOrder(view)).toEqual(["1", "2"]);
    expect(document.activeElement).toBe(focused);

    await vi.advanceTimersByTimeAsync(4999);
    flush();
    expect(rowOrder(view)).toEqual(["1", "2"]);
    await vi.advanceTimersByTimeAsync(2);
    await settleFake();

    expect(rowOrder(view)).toEqual(["2", "1"]);
    expect(view.getByText("First").closest("article")).toBe(row);
    expect(document.activeElement).toBe(focused);
    expect(
      view.getByRole("button", {
        name: "Status: Waiting. Change status of First",
      }),
    ).toBeTruthy();
  });

  it("extends the focus window by five seconds on a key at four seconds", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let tasks = [
      task(1, "in_progress", { title: "First" }),
      task(2, "in_progress", { title: "Second" }),
    ];
    const { view } = await mountFake({
      initial: { ...base, tasks },
      handle: (request) =>
        request.kind === "list" ? { ...base, tasks, runs: [liveRuns[1]] } : { runs: [] },
    });
    const focused = view.getByRole("button", {
      name: "Status: In progress. Change status of First",
    });
    focused.focus();
    flush();
    tasks = [
      task(1, "waiting", { title: "First", runs: ["rr"] }),
      task(2, "in_progress", { title: "Second" }),
    ];
    topics.publish({ activationEpoch: 1, revision: 1 });
    await settleFake();
    await vi.advanceTimersByTimeAsync(4000);
    flush();
    expect(rowOrder(view)).toEqual(["1", "2"]);
    fireEvent.keyDown(focused, { key: "a" });
    flush();
    await vi.advanceTimersByTimeAsync(2000);
    await settleFake();
    expect(rowOrder(view)).toEqual(["1", "2"]);
    await vi.advanceTimersByTimeAsync(3001);
    await settleFake();
    expect(rowOrder(view)).toEqual(["2", "1"]);
    expect(document.activeElement).toBe(focused);
  });
});

it("places a quiet worker before running and finished tasks without changing its stored status", async () => {
  const { view } = await mount({
    initial: { ...base, tasks: [
      task(3, "done"),
      task(2, "in_progress", { title: "Active", runs: ["active"] }),
      task(1, "in_progress", { title: "Quiet", runs: ["rr"] }),
    ], runs: [
      { ...liveRuns[1], updatedAt: Date.now() - 600000, quietSince: Date.now() - 120000 },
      { ...liveRuns[1], runId: "active", updatedAt: Date.now() - 600000 },
    ] },
  });
  const list = view.getByRole("list", { name: "Task list" });
  expect(list.textContent).toMatch(/Needs you.*Quiet.*Needs check.*In progress.*Active.*Finished/);
  expect(view.getByRole("button", {name: "Status: In progress. Change status of Quiet"})).toBeTruthy();
  expect(view.getByRole("button", {name: "Open tab"})).toBeTruthy();
});
