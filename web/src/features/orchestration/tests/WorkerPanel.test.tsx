import {
  cleanup,
  fireEvent,
  render,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush, onCleanup, Show } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { choose } from "@/ui/tests/choose";
import { shortCommand } from "../StartCoordinator";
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
  expect(view.getByText("Tasks · A")).toBeTruthy();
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

it("starts a coordinator in one click with the shown command and last agent", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    canManage: true,
    lastProvider: "codex",
    added: { codex: "--full", claude: "--other" },
    approval: "ask",
    canSetApproval: true,
  };
  const { view, send, focus } = await mount({
    initial,
    handle: (request) =>
      request.kind === "startCoordinator"
        ? { runs: [], tabId: 12 }
        : request.kind === "list"
          ? initial
          : { runs: [] },
  });
  const agent = view.getByRole<HTMLButtonElement>("button", {
    name: /^Coordinator agent/,
  });
  expect(agent.textContent).toBe("Codex");
  expect(view.getByText(/Runs:/).parentElement?.textContent).toContain(
    "codex --safe --full",
  );
  fireEvent.click(view.getByRole("button", { name: "Start terminal coordinator" }));
  await waitFor(() => expect(kinds(send)).toContain("startCoordinator"));
  const request = send.mock.calls.find(
    ([r]) => r.kind === "startCoordinator",
  )![0];
  expect(request).toMatchObject({
    kind: "startCoordinator",
    spaceId: "A",
    provider: "codex",
    command: "codex --safe",
    resume: false,
  });
  expect((request as { requestId: string }).requestId).toMatch(
    /^[0-9a-f]{32}$/,
  );
  await waitFor(() => expect(focus).toHaveBeenCalledWith(12));
});

it("uses the first available agent and adopts an open agent", async () => {
  const adopt = vi.fn();
  const { view } = await mount({
    initial: { runs: [], canStart: true },
    props: {
      agents: [
        { tabId: 7, pane: 3, title: "docs", name: "Claude", status: "idle" },
      ],
      adopt,
    },
  });
  const agent = view.getByRole<HTMLButtonElement>("button", {
    name: /^Coordinator agent/,
  });
  expect(agent.textContent).toBe("Claude");
  expect(view.getByText(/docs · Claude idle/)).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Let it use workers" }));
  expect(adopt).toHaveBeenCalledWith(7, 3);
});

it("adopts with the agent's pane and pastes into the tab the host answers with", async () => {
  const insert = vi.fn();
  const { view, send } = await mount({
    initial: { runs: [], canStart: true },
    props: {
      activePane: 99,
      insert,
      agents: [
        { tabId: 12, pane: 34, title: "lead", name: "Claude", status: "idle" },
      ],
    },
    handle: (request) =>
      request.kind === "bindCoordinator"
        ? { runs: [], tabId: 20, startText: "Use tyller to split the job." }
        : undefined,
  });
  fireEvent.click(view.getByRole("button", { name: "Let it use workers" }));
  await waitFor(() => expect(kinds(send)).toContain("bindCoordinator"));
  expect(
    send.mock.calls.find(([r]) => r.kind === "bindCoordinator")![0],
  ).toMatchObject({ kind: "bindCoordinator", pane: 34, enable: true });
  await waitFor(() =>
    expect(insert).toHaveBeenCalledWith(20, "Use tyller to split the job."),
  );
});

it("shows the reason and no start buttons without manage", async () => {
  const { view } = await mount({
    initial: { runs: [], canStart: false, canManage: false },
    props: { agents: [{ tabId: 7, pane: 3, name: "Claude", status: "idle" }] },
  });
  expect(view.getByText(/permission to manage this Space/)).toBeTruthy();
  expect(view.queryByRole("button", { name: "Start terminal coordinator" })).toBeNull();
  expect(view.queryByRole("button", { name: "Let it use workers" })).toBeNull();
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

it("shows runs and legacy coordinator fields from an old host", async () => {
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
  expect(view.getByText("Coordinator · lead")).toBeTruthy();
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

it.each([
  ["codex --search --full", "codex --search --full"],
  ["/home/me/.local/bin/claude --add-dir /srv/x", "…/claude --add-dir /srv/x"],
  [String.raw`C:\bin\claude.exe --yolo`, "…/claude.exe --yolo"],
  ["MODE=/a/b claude --yolo", "MODE=/a/b claude --yolo"],
  ["npx @scope/agent --yolo", "npx @scope/agent --yolo"],
])("shortens only the program's folder in %s", (command, shown) => {
  expect(shortCommand(command)).toBe(shown);
});
