import { choose } from "@/ui/tests/choose";
import {
  cleanup,
  fireEvent,
  render,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush, onCleanup, Show } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApprovalMode } from "../ApprovalMode";
import WorkerPanel, {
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
vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => undefined,
  useTopic: (name: string) => {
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
  enabledAgentProfiles: () =>
    [
      ["Claude", "claude --full"],
      ["Codex", "codex --safe"],
      ["Antigravity", "agy"],
      ["OpenCode", "opencode"],
    ].map(([label, command]) => ({
      id: label.toLowerCase(),
      label,
      command,
      icon: label.toLowerCase(),
      enabled: true,
      workspaceCommands: {},
    })),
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

async function mount(
  options: {
    initial?: WorkerResult;
    handle?: Handle;
    props?: Partial<WorkerPanelProps>;
  } = {},
) {
  const initial = options.initial ?? {
    runs: [],
    canStart: true,
    canManage: true,
  };
  const [id, change] = createSignal("A");
  const focus = vi.fn();
  const close = vi.fn();
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
    async (request) => {
      refuseUnknown(request);
      const custom = options.handle?.(request);
      if (custom !== undefined) return await custom;
      if (request.kind === "list") return initial;
      return { runs: initial.runs ?? [] };
    },
  );
  const view = render(() => (
    <WorkerPanel
      spaceId={id()}
      name={id()}
      activationEpoch={1}
      bootId={boot}
      send={send}
      focus={focus}
      close={close}
      {...options.props}
    />
  ));
  flush();
  await settle();
  return { view, send, focus, close, change, initial, id };
}

type Mounted = Awaited<ReturnType<typeof mount>>;

const finishedJob: WorkerResult = {
  runs: [],
  canStart: true,
  canManage: true,
  finished: [
    {
      taskId: "t1",
      title: "Fix CSV",
      tabName: "backend",
      provider: "claude",
      model: "opus",
      role: "reviewer",
      state: "done",
    },
  ],
};
const nextText = (view: Mounted["view"]) =>
  view.getByLabelText("What should it do next?") as HTMLTextAreaElement;
function continueWith(view: Mounted["view"], text: string) {
  fireEvent.click(view.getAllByRole("button", { name: "Continue" })[0]);
  flush();
  fireEvent.input(nextText(view), { target: { value: text } });
  flush();
}
const startNext = (view: Mounted["view"]) =>
  within(view.getByRole("group", { name: "Continue" })).getByRole("button", {
    name: "Start",
  }) as HTMLButtonElement;

const kinds = (send: Mounted["send"]) =>
  send.mock.calls.map(([request]) => request.kind);

it("heads with the Space and shows one page without tabs or a worker form", async () => {
  const { view } = await mount();
  expect(view.getByTitle("Tasks · A")).toBeTruthy();
  expect(view.queryByRole("tab")).toBeNull();
  for (const name of ["Refresh", "Start...", "Add worker", "Review tasks"])
    expect(view.queryByRole("button", { name })).toBeNull();
  const [coordinator, tasks] = [
    view.getByRole("region", { name: "Coordinator" }),
    view.getByRole("region", { name: "Tasks" }),
  ];
  expect(
    coordinator.compareDocumentPosition(tasks) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
});

it("shows the empty state only when there are no tasks", async () => {
  const line = "No tasks yet.";
  const fresh = await mount();
  expect(fresh.view.getAllByText(line)).toHaveLength(1);
  cleanup();
  const { view } = await mount({ initial: finishedJob });
  expect(view.queryByText(line)).toBeNull();
});

it("hides the chat shortcut on the active Coordinator tab and worktrees without tasks", async () => {
  const openChat = vi.fn();
  const { view } = await mount({
    props: { openChat, worktreeRoot: "/repo", onOpenWorktree: vi.fn() },
  });
  const tabs = [{ id: 4, kind: "preview", url: "tyller://Coordinator" }];
  topics.publish({ tabs, activeTabId: 4 });
  expect(view.queryByText("Open Coordinator")).toBeNull();
  expect(view.queryByText("Isolated Git worktrees")).toBeNull();
  expect(view.getByRole("button", { name: "Tasks" })).toBeTruthy();
  expect(view.getByRole("button", { name: "Sessions" })).toBeTruthy();
  topics.publish({ tabs, activeTabId: 5 });
  fireEvent.click(view.getByText("Open Coordinator"));
  expect(openChat).toHaveBeenCalledOnce();
});

it("shows the approval mode as ask by default and sends setApproval once", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    approval: "ask",
    canSetApproval: true,
    lastProvider: "claude",
  };
  let finish!: (result: WorkerResult) => void;
  const { view, send } = await mount({
    initial,
    handle: (request) =>
      request.kind === "setApproval"
        ? new Promise<WorkerResult>((resolve) => (finish = resolve))
        : request.kind === "list"
          ? initial
          : { runs: [] },
  });
  const mode = view.getByRole<HTMLButtonElement>("button", {
    name: /^Worker approval/,
  });
  expect(mode.textContent).toBe("Ask permission");
  expect(
    view.queryByText(
      "Workers start without asking, at most 4 at once, at your cost.",
    ),
  ).toBeNull();
  await choose(mode, "Always allow");
  flush();
  expect(kinds(send).filter((kind) => kind === "setApproval")).toHaveLength(1);
  expect(
    view.getByText(
      "Workers start without asking, at most 4 at once, at your cost.",
    ),
  ).toBeTruthy();
  expect(mode.disabled).toBe(true);
  flush();
  expect(kinds(send).filter((kind) => kind === "setApproval")).toHaveLength(1);
  finish({ runs: [], approval: "always" });
  await settle();
  expect(mode.textContent).toBe("Always allow");
  expect(
    view.getByText(
      "Workers start without asking, at most 4 at once, at your cost.",
    ),
  ).toBeTruthy();
  const request = send.mock.calls.find(([r]) => r.kind === "setApproval")![0];
  expect(request).toMatchObject({
    kind: "setApproval",
    mode: "always",
    spaceId: "A",
  });
});

it("returns the approval mode to the old value on an error", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    approval: "ask",
    canSetApproval: true,
  };
  const { view, send } = await mount({
    initial,
    handle: (request) =>
      request.kind === "setApproval"
        ? Promise.reject(new Error("Cannot save team settings"))
        : request.kind === "list"
          ? initial
          : { runs: [] },
  });
  const mode = view.getByRole<HTMLButtonElement>("button", {
    name: /^Worker approval/,
  });
  await choose(mode, "Always allow");
  expect((await view.findByRole("alert")).textContent).toContain(
    "The team settings could not be saved.",
  );
  expect(mode.textContent).toBe("Ask permission");
  expect(kinds(send).filter((kind) => kind === "setApproval")).toHaveLength(1);
});

it("saves the sub-worker levels once and goes back on an error", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    approval: "ask",
    canSetApproval: true,
    subWorkerLevels: 3,
  };
  let refuse = false;
  const { view, send } = await mount({
    initial,
    handle: (request) => {
      if (request.kind === "list") return initial;
      if (request.kind !== "setSubLevels") return { runs: [] };
      if (refuse) return Promise.reject(new Error("Cannot save team settings"));
      return { runs: [], subWorkerLevels: request.levels };
    },
  });
  const levels = view.getByRole<HTMLButtonElement>("button", { name: /^Sub-worker levels/ });
  expect(levels.textContent).toBe("3 levels");
  await choose(levels, "Off");
  await settle();
  expect(levels.textContent).toBe("Off");
  expect(view.getByText("Only the Coordinator starts workers.")).toBeTruthy();
  expect(send.mock.calls.map(([r]) => r).filter((r) => r.kind === "setSubLevels")).toMatchObject([
    { levels: 0, spaceId: "A" },
  ]);
  refuse = true;
  await choose(levels, "1 level");
  expect((await view.findByRole("alert")).textContent).toContain("The team settings could not be saved.");
  expect(levels.textContent).toBe("Off");
});

it("asks for plan approval only when the owner turns it on, and is absent on an old host", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    approval: "ask",
    canSetApproval: true,
    planFirst: false,
  };
  const { view, send } = await mount({
    initial,
    handle: (request) => {
      if (request.kind === "list") return initial;
      return request.kind === "setPlanFirst" ? { runs: [], planFirst: request.on } : { runs: [] };
    },
  });
  const plan = view.getByRole<HTMLButtonElement>("button", { name: /^Plan approval/ });
  expect(plan.textContent).toBe("Show and go on");
  await choose(plan, "Approve plan first");
  await settle();
  expect(plan.textContent).toBe("Approve plan first");
  expect(view.getByText(/waits for your answer before its workers start/)).toBeTruthy();
  expect(send.mock.calls.map(([r]) => r).filter((r) => r.kind === "setPlanFirst")).toMatchObject([
    { on: true, spaceId: "A" },
  ]);
  cleanup();
  const old = await mount({ initial: { ...initial, planFirst: undefined } });
  expect(old.view.queryByRole("button", { name: /^Plan approval/ })).toBeNull();
  cleanup();
  const guest = await mount({ initial: { ...initial, canSetApproval: false } });
  expect(guest.view.getByRole<HTMLButtonElement>("button", { name: /^Plan approval/ }).disabled).toBe(true);
});

it("shows the sub-worker levels read-only without the right and absent on an old host", async () => {
  const base: WorkerResult = { runs: [], canStart: true, approval: "ask" };
  const readOnly = await mount({ initial: { ...base, subWorkerLevels: 1, canSetApproval: false } });
  expect(
    readOnly.view.getByRole<HTMLButtonElement>("button", { name: /^Sub-worker levels/ }).disabled,
  ).toBe(true);
  cleanup();
  const old = await mount({ initial: base });
  expect(old.view.queryByRole("button", { name: /^Sub-worker levels/ })).toBeNull();
});

it("shows the approval mode read-only without the right and absent on an old host", async () => {
  const readOnly = await mount({
    initial: {
      runs: [],
      canStart: true,
      approval: "ask",
      canSetApproval: false,
    },
  });
  expect(
    readOnly.view.getByRole<HTMLButtonElement>("button", {
      name: /^Worker approval/,
    }).disabled,
  ).toBe(true);
  cleanup();
  const old = await mount({ initial: { runs: [], canStart: true } });
  expect(
    old.view.queryByRole("button", { name: /^Worker approval/ }),
  ).toBeNull();
});

it("keeps the typed text through closing and withdraws a late review", async () => {
  const [open, setOpen] = createSignal(true);
  let finishReserve!: (result: WorkerResult) => void;
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
    async (request) => {
      if (request.kind === "list") return finishedJob;
      if (request.kind === "reserve")
        return await new Promise<WorkerResult>(
          (resolve) => (finishReserve = resolve),
        );
      return { runs: [] };
    },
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
  continueWith(view, "Do the part");
  fireEvent.click(startNext(view));
  flush();
  const reserved = send.mock.calls.find(([r]) => r.kind === "reserve")![0] as {
    requestId: string;
  };
  setOpen(false);
  flush();
  finishReserve({ runs: [], approvalId: "late" });
  await settle();
  expect(send.mock.calls.find(([r]) => r.kind === "cancel")![0]).toMatchObject({
    requestId: reserved.requestId,
    approvalId: "late",
  });
  expect(kinds(send)).not.toContain("approve");
  setOpen(true);
  flush();
  await settle();
  expect(nextText(view).value).toBe("Do the part");
});

it("starts one worker on two fast clicks and closes the box", async () => {
  const { view, send } = await mount({
    initial: finishedJob,
    handle: (request) =>
      request.kind === "reserve"
        ? { runs: [], approvalId: "ticket" }
        : undefined,
  });
  continueWith(view, "Now the errors");
  const start = startNext(view);
  fireEvent.click(start);
  fireEvent.click(start);
  await waitFor(() => expect(kinds(send)).toContain("approve"));
  await settle();
  for (const kind of ["reserve", "approve"])
    expect(kinds(send).filter((k) => k === kind)).toHaveLength(1);
  expect(send.mock.calls.find(([r]) => r.kind === "approve")![0]).toMatchObject(
    { approvalId: "ticket", members: [{ brief: "Now the errors" }] },
  );
  expect(view.queryByRole("group", { name: "Continue" })).toBeNull();
});

it.each(["reserve", "approve"] as const)(
  "shows why the host refused the %s and keeps the text for another try",
  async (step) => {
    let refuse = true;
    const { view, send } = await mount({
      initial: finishedJob,
      handle: (request) => {
        if (request.kind === step && refuse)
          return Promise.reject(new Error("limit_reached"));
        return request.kind === "reserve"
          ? { runs: [], approvalId: "ticket" }
          : undefined;
      },
    });
    continueWith(view, "Now the errors");
    fireEvent.click(startNext(view));
    expect((await view.findByRole("alert")).textContent).toContain(
      "Four workers are already open",
    );
    await settle();
    expect(nextText(view).value).toBe("Now the errors");
    if (step === "reserve") expect(kinds(send)).not.toContain("approve");
    else expect(kinds(send)).toContain("cancel");
    refuse = false;
    fireEvent.click(startNext(view));
    await waitFor(() =>
      expect(view.queryByRole("group", { name: "Continue" })).toBeNull(),
    );
    const ids = send.mock.calls.flatMap(([r]) =>
      r.kind === "reserve" ? [r.requestId] : [],
    );
    expect(new Set(ids).size).toBe(2);
  },
);

it("keeps the text over a list refresh, opens one box, and closes on Escape and Cancel", async () => {
  const initial: WorkerResult = {
    ...finishedJob,
    finished: [
      ...finishedJob.finished!,
      { taskId: "t2", title: "Add tests", tabName: "tests", state: "done" },
    ],
  };
  const { view, send } = await mount({ initial });
  continueWith(view, "Half a sent");
  const lists = kinds(send).filter((kind) => kind === "list").length;
  topics.publish({ activationEpoch: 1, revision: 9 });
  await settle();
  expect(kinds(send).filter((kind) => kind === "list")).toHaveLength(lists + 1);
  expect(nextText(view).value).toBe("Half a sent");
  expect(document.activeElement).toBe(nextText(view));
  const [first, second] = view.getAllByRole("button", { name: "Continue" });
  fireEvent.click(second);
  flush();
  expect(view.getAllByRole("group", { name: "Continue" })).toHaveLength(1);
  expect(nextText(view).closest("article")!.textContent).toContain("Add tests");
  expect(startNext(view).disabled).toBe(true);
  fireEvent.keyDown(nextText(view), { key: "Escape" });
  flush();
  expect(view.queryByRole("group", { name: "Continue" })).toBeNull();
  expect(document.activeElement).toBe(second);
  fireEvent.click(first);
  flush();
  fireEvent.click(
    within(view.getByRole("group", { name: "Continue" })).getByRole("button", {
      name: "Cancel",
    }),
  );
  flush();
  expect(view.queryByRole("group", { name: "Continue" })).toBeNull();
  expect(kinds(send)).not.toContain("reserve");
});

it("ignores a stale list reply after the Space changes", async () => {
  let finishA!: (result: WorkerResult) => void;
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>((request) => {
    if (request.kind !== "list") return Promise.resolve({ runs: [] });
    if (request.spaceId === "A")
      return new Promise<WorkerResult>((resolve) => (finishA = resolve));
    return Promise.resolve({
      runs: [
        {
          runId: "b1",
          tabName: "bee",
          status: "running",
          revision: 1,
          canTakeover: false,
        },
      ],
    });
  });
  const [id, change] = createSignal("A");
  const view = render(() => (
    <WorkerPanel
      spaceId={id()}
      name={id()}
      activationEpoch={1}
      bootId={boot}
      send={send}
      focus={vi.fn()}
      close={vi.fn()}
    />
  ));
  flush();
  change("B");
  flush();
  await settle();
  expect(view.getByText("bee")).toBeTruthy();
  finishA({
    runs: [
      {
        runId: "a1",
        tabName: "aye",
        status: "running",
        revision: 1,
        canTakeover: false,
      },
    ],
  });
  await settle();
  expect(view.queryByText("aye")).toBeNull();
  expect(view.getByText("bee")).toBeTruthy();
});

it("releases the workers topic when the Space is off and takes it again when on", async () => {
  await mount();
  expect(topics.names).toContain("workers:A");
  topics.publish({
    spaces: [{ id: "A", orchestration: { enabled: false } }],
  });
  flush();
  await settle();
  expect(topics.names).not.toContain("workers:A");
  topics.publish({
    spaces: [{ id: "A", orchestration: { enabled: true } }],
  });
  flush();
  await settle();
  expect(topics.names).toContain("workers:A");
});

it("shows runs without legacy coordinator controls from an old host", async () => {
  const { view } = await mount({
    initial: {
      runs: [
        {
          runId: "r1",
          tabName: "job",
          status: "running",
          revision: 1,
          canTakeover: false,
          provider: "claude",
        },
      ],
      canManage: true,
      mcp: true,
      coordinator: 4,
      coordinatorName: "lead",
      proposals: [
        {
          id: "p1",
          member: { provider: "claude", tabName: "backend", brief: "Do" },
        },
      ],
    },
  });
  expect(view.queryByText("Coordinator · lead")).toBeNull();
  expect(view.getByText("job")).toBeTruthy();
});

it("continues without sending the host's display fields", async () => {
  const { view, send } = await mount({
    initial: finishedJob,
    handle: (request) =>
      request.kind === "reserve"
        ? {
            runs: [],
            approvalId: "ticket",
            members: request.members.map((m) => ({ ...m, ...DISPLAY_FIELDS })),
          }
        : undefined,
  });
  continueWith(view, "Part 2");
  fireEvent.click(startNext(view));
  await waitFor(() => expect(kinds(send)).toContain("approve"));
  for (const kind of ["reserve", "approve"]) {
    const request = send.mock.calls.find(([r]) => r.kind === kind)![0];
    for (const member of (request as { members: object[] }).members)
      expect(
        Object.keys(member).filter((key) => !HOST_KEYS.includes(key)),
      ).toEqual([]);
  }
});

it.each([true, false])("shows the live host rule for Ask first (compact %s)", (compact) => {
  const view = render(() => (
    <ApprovalMode compact={compact} approval="ask" onChange={async () => {}} />
  ));
  topics.publish({ autoApproveWorkerRequests: true });
  flush();
  expect(view.getByText(/clean local worktrees start without asking/).textContent)
    .toContain(compact ? "Auto-approve is on in Settings" : "turn off Auto-approve worker requests in Settings");
  topics.publish({ autoApproveWorkerRequests: false });
  flush();
  expect(view.getByText("You approve each worker before it starts.")).toBeTruthy();
  expect(view.queryByText(/clean local worktrees/)).toBeNull();
});
