import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { flush, onCleanup } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { MISSING_NOTICE, TAKEN_OVER_NOTICE } from "../TaskRow";
import WorkerPanel, {
  type CoordinatorState,
  type WorkerPanelProps,
  type WorkerRequest,
  type WorkerResult,
} from "../WorkerPanel";

const topics = vi.hoisted(() => ({
  names: [] as string[],
  value: (() => undefined) as () => unknown,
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
  enabledAgentProfiles: () => [
    {
      id: "claude",
      label: "Claude",
      command: "claude --full",
      icon: "claude",
      enabled: true,
      workspaceCommands: {},
    },
    {
      id: "codex",
      label: "Codex",
      command: "codex --safe",
      icon: "codex",
      enabled: true,
      workspaceCommands: {},
    },
  ],
}));

let boot = "";
let boots = 0;
beforeEach(() => {
  boot = `boot-${++boots}`;
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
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

async function openMore(view: Mounted["view"]) {
  fireEvent.click(view.getByRole("button", { name: "More: coordinator" }));
  flush();
  await screen.findByRole("menu", { name: "More: coordinator" });
}

async function pickMore(name: string) {
  fireEvent.click(await screen.findByRole("menuitem", { name }));
  flush();
}

const runningState = {
  state: "running" as const,
  name: "lead",
  provider: "claude",
  tabId: 9,
  startedAt: Date.now() - 25 * 60_000,
  canStop: true,
};

it("shows coordinator state, stops once after asking, and says workers keep running", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    canManage: true,
    coordinatorState: runningState,
  };
  const { view, send, focus } = await mount({
    initial,
    handle: (request) =>
      request.kind === "list"
        ? initial
        : request.kind === "stopCoordinator"
          ? { runs: [] }
          : { runs: [] },
  });
  expect(view.getByText(/lead · running/)).toBeTruthy();
  expect(view.getByText(/25 min/)).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Open tab" }));
  expect(focus).toHaveBeenCalledWith(9);
  await openMore(view);
  await pickMore("Stop...");
  expect(kinds(send)).not.toContain("stopCoordinator");
  const group = view.getByRole("group", { name: "Confirm stop coordinator" });
  expect(group.textContent).toContain("workers keep running");
  fireEvent.click(view.getByRole("button", { name: "Cancel" }));
  flush();
  expect(
    view.queryByRole("group", { name: "Confirm stop coordinator" }),
  ).toBeNull();
  expect(kinds(send)).not.toContain("stopCoordinator");
  await openMore(view);
  await pickMore("Stop...");
  const confirm = view.getByRole("button", { name: "Confirm stop" });
  fireEvent.click(confirm);
  fireEvent.click(confirm);
  await waitFor(() => expect(kinds(send)).toContain("stopCoordinator"));
  await settle();
  const stops = send.mock.calls.filter(([r]) => r.kind === "stopCoordinator");
  expect(stops).toHaveLength(1);
  expect(stops[0][0]).toMatchObject({ kind: "stopCoordinator", tabId: 9 });
});

it("asks once before replacing and then stops and starts a new coordinator", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    canManage: true,
    coordinatorState: runningState,
  };
  const { view, send, focus } = await mount({
    initial,
    handle: (request) =>
      request.kind === "list"
        ? initial
        : request.kind === "startCoordinator"
          ? { runs: [], tabId: 12 }
          : { runs: [] },
  });
  await openMore(view);
  await pickMore("Replace...");
  expect(kinds(send)).not.toContain("stopCoordinator");
  expect(kinds(send)).not.toContain("startCoordinator");
  const group = view.getByRole("group", {
    name: "Confirm replace coordinator",
  });
  expect(group.textContent).toContain("workers keep running");
  fireEvent.click(view.getByRole("button", { name: "Confirm replace" }));
  await waitFor(() => expect(kinds(send)).toContain("startCoordinator"));
  await settle();
  const order = kinds(send);
  expect(order.indexOf("stopCoordinator")).toBeLessThan(
    order.indexOf("startCoordinator"),
  );
  expect(
    send.mock.calls.find(([r]) => r.kind === "startCoordinator")![0],
  ).toMatchObject({
    kind: "startCoordinator",
    provider: "claude",
    command: "claude --full",
    resume: false,
  });
  await waitFor(() => expect(focus).toHaveBeenCalledWith(12));
});

it("unbinds a hand-bound or legacy coordinator", async () => {
  const legacy: WorkerResult = {
    runs: [],
    canManage: true,
    mcp: true,
    coordinator: 4,
    coordinatorName: "lead",
  };
  const old = await mount({ initial: legacy });
  expect(old.view.getByText("Coordinator · lead")).toBeTruthy();
  fireEvent.click(old.view.getByRole("button", { name: "More: coordinator" }));
  flush();
  await pickMore("Unbind");
  await waitFor(() => expect(kinds(old.send)).toContain("bindCoordinator"));
  expect(
    old.send.mock.calls.find(([r]) => r.kind === "bindCoordinator")![0],
  ).toMatchObject({ kind: "bindCoordinator", pane: null });
  cleanup();
  const hand = await mount({
    initial: {
      runs: [],
      canManage: true,
      coordinatorState: { ...runningState, canStop: false, byHand: true },
    },
  });
  fireEvent.click(hand.view.getByRole("button", { name: "More: coordinator" }));
  flush();
  await pickMore("Unbind");
  await waitFor(() => expect(kinds(hand.send)).toContain("bindCoordinator"));
});

it("resumes an ended coordinator", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    coordinatorState: {
      state: "ended",
      name: "lead",
      provider: "claude",
      startedAt: Date.now() - 60_000,
      canResume: true,
    },
  };
  const { view, send } = await mount({
    initial,
    handle: (request) =>
      request.kind === "list"
        ? initial
        : request.kind === "startCoordinator"
          ? { runs: [], tabId: 20 }
          : { runs: [] },
  });
  fireEvent.click(view.getByRole("button", { name: "Resume" }));
  await waitFor(() => expect(kinds(send)).toContain("startCoordinator"));
  expect(
    send.mock.calls.find(([r]) => r.kind === "startCoordinator")![0],
  ).toMatchObject({
    kind: "startCoordinator",
    provider: "claude",
    command: "claude --full",
    resume: true,
  });
});

it("says on Resume that workers from before are not picked up only while some run", async () => {
  const ended = {
    state: "ended" as const,
    name: "lead",
    provider: "claude",
    startedAt: Date.now() - 60_000,
    canResume: true,
  };
  const idle = await mount({
    initial: { runs: [], canManage: true, coordinatorState: ended },
  });
  expect(idle.view.queryByText(/not picked up again/)).toBeNull();
  cleanup();
  const running = await mount({
    initial: {
      runs: [
        {
          runId: "r1",
          tabName: "job",
          status: "running",
          revision: 1,
          canTakeover: false,
        },
      ],
      canManage: true,
      coordinatorState: ended,
    },
  });
  expect(
    running.view.getByText(
      "Workers still running from before are not picked up again.",
    ),
  ).toBeTruthy();
  cleanup();
  const done = await mount({
    initial: {
      runs: [
        {
          runId: "r2",
          tabName: "done-job",
          status: "complete",
          revision: 1,
          canTakeover: false,
        },
      ],
      canManage: true,
      coordinatorState: ended,
    },
  });
  expect(done.view.queryByText(/not picked up again/)).toBeNull();
});

it("offers a manual paste with a copy button", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    coordinatorState: {
      state: "ended",
      name: "lead",
      provider: "pi",
      startedAt: Date.now() - 60_000,
      canResume: false,
      paste: "Wait for the person's task.",
    },
  };
  const { view } = await mount({ initial });
  expect(view.getByText("Wait for the person's task.")).toBeTruthy();
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  fireEvent.click(view.getByRole("button", { name: "Copy" }));
  await waitFor(() =>
    expect(writeText).toHaveBeenCalledWith("Wait for the person's task."),
  );
});

it("copies the start text and opens the coordinator's tab with one button", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  const running = (pasteState?: "typing"): WorkerResult => ({
    runs: [],
    canManage: true,
    coordinatorState: {
      state: "running",
      name: "lead",
      provider: "freebuff",
      tabId: 5,
      paste: "Wait for the person's task.",
      pasteState,
    },
  });
  const typing = await mount({ initial: running("typing") });
  expect(
    typing.view.queryByRole("button", { name: "Copy & open tab" }),
  ).toBeNull();
  expect(typing.view.getByRole("button", { name: "Open tab" })).toBeTruthy();
  cleanup();

  const { view, focus } = await mount({ initial: running() });
  expect(view.queryByRole("button", { name: "Open tab" })).toBeNull();
  expect(
    view.getByText(/^Copy the start text, then .* and Enter in "lead"\.$/),
  ).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Copy & open tab" }));
  await waitFor(() => expect(focus).toHaveBeenCalledWith(5));
  expect(writeText).toHaveBeenCalledWith("Wait for the person's task.");
});

it("shows the same paste state lines for the coordinator start text", async () => {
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
  for (const state of Object.keys(lines)) {
    const { view } = await mount({
      initial: {
        runs: [],
        canManage: true,
        coordinatorState: {
          state: "ended",
          name: "lead",
          provider: "pi",
          startedAt: Date.now() - 60_000,
          canResume: false,
          paste: "Wait for the person's task.",
          pasteState: state as never,
        },
      },
    });
    expect(view.getByText(lines[state])).toBeTruthy();
    cleanup();
  }
  for (const pasteState of [undefined, "sideways"]) {
    const { view } = await mount({
      initial: {
        runs: [],
        canManage: true,
        coordinatorState: {
          state: "ended",
          name: "lead",
          provider: "pi",
          startedAt: Date.now() - 60_000,
          canResume: false,
          paste: "Wait for the person's task.",
          ...(pasteState ? { pasteState: pasteState as never } : {}),
        },
      },
    });
    expect(view.getByText("Wait for the person's task.")).toBeTruthy();
    for (const line of Object.values(lines))
      expect(view.queryByText(line)).toBeNull();
    cleanup();
  }
});

it("puts the approval mode at the top and shows the allowed line with End once", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    canManage: true,
    approval: "always",
    canSetApproval: true,
    allowed: {
      atOnce: 3,
      total: 10,
      used: 2,
      providers: ["claude", "codex"],
    },
    canAllow: true,
    coordinatorState: runningState,
  };
  const { view, send } = await mount({ initial });
  const mode = view.getByRole("button", { name: /^Worker approval/ });
  expect(mode.textContent).toBe("Always allow");
  expect(
    view.getByText(
      "Workers start without asking, at most 4 at once, at your cost.",
    ),
  ).toBeTruthy();
  expect(mode.closest("details")).toBeNull();
  expect(
    view.getByText(
      "Allowed for this session: Claude and Codex, 3 at once, 2 of 10 used.",
    ),
  ).toBeTruthy();
  expect(view.getByRole("button", { name: "End" })).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "End" }));
  await waitFor(() => expect(kinds(send)).toContain("endAllow"));
});

const storedTeam = {
  revision: 7,
  instructions: "Be brief",
  skills: [{ id: "repo", text: "Read the repo" }],
  shared: ["repo"],
  roles: [
    {
      id: "backend",
      provider: "claude",
      instructions: "API",
      skills: ["repo"],
    },
  ],
  models: [{ provider: "claude", model: "opus" }],
  mcp: true,
  coordinator: { provider: "claude", model: "opus", instructions: "Wait" },
  approval: "ask" as const,
  // A field of a newer host must come back too.
  later: 1,
};
const withTeam =
  (initial: WorkerResult, team: typeof storedTeam): Handle =>
  (request) =>
    request.kind === "settings"
      ? { runs: [], team }
      : request.kind === "saveSettings"
        ? { runs: [], team: { ...request.team, revision: 8 } }
        : request.kind === "list"
          ? initial
          : { runs: [] };

it("folds Coordinator settings into the menu and saves them with the rest of the team unchanged", async () => {
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    canManage: true,
    mcp: true,
    coordinatorState: runningState,
  };
  const { view, send } = await mount({
    initial,
    props: { activePane: 4 },
    handle: withTeam(initial, storedTeam),
  });
  expect(view.queryByLabelText("Coordinator model")).toBeNull();
  expect(view.queryByText("Advanced")).toBeNull();
  expect(view.queryByText("Agent commands are off")).toBeNull();
  await openMore(view);
  await pickMore("Coordinator settings");
  await settle();
  const model = view.getByLabelText("Coordinator model") as HTMLInputElement;
  expect(model.value).toBe("opus");
  expect(view.queryByLabelText("Start text")).toBeNull();
  fireEvent.change(model, { target: { value: "sonnet" } });
  await waitFor(() => expect(kinds(send)).toContain("saveSettings"));
  expect(
    send.mock.calls.find(([r]) => r.kind === "saveSettings")![0],
  ).toMatchObject({
    team: {
      ...storedTeam,
      coordinator: { ...storedTeam.coordinator, model: "sonnet" },
    },
  });
  await settle();
  await openMore(view);
  await pickMore("Use current terminal");
  await waitFor(() => expect(kinds(send)).toContain("bindCoordinator"));
  expect(
    send.mock.calls.find(([r]) => r.kind === "bindCoordinator")![0],
  ).toMatchObject({ kind: "bindCoordinator", pane: 4 });
});

it("opens Coordinator settings from the start row", async () => {
  const initial: WorkerResult = { runs: [], canStart: true, canManage: true };
  const { view } = await mount({
    initial,
    handle: withTeam(initial, storedTeam),
  });
  const button = view.getByRole("button", { name: "Coordinator settings" });
  expect(button.getAttribute("aria-expanded")).toBe("false");
  fireEvent.click(button);
  await settle();
  expect(button.getAttribute("aria-expanded")).toBe("true");
  expect(
    (view.getByLabelText("Coordinator model") as HTMLInputElement).value,
  ).toBe("opus");
});

it("offers to turn agent commands on only when a stored team has them off", async () => {
  const off = { ...storedTeam, mcp: false };
  const initial: WorkerResult = {
    runs: [],
    canStart: true,
    canManage: true,
    mcp: false,
  };
  const fresh = await mount({
    initial,
    handle: withTeam(initial, { ...off, revision: 0 }),
  });
  await settle();
  expect(fresh.view.queryByText("Agent commands are off")).toBeNull();
  cleanup();
  const { view, send } = await mount({
    initial,
    handle: withTeam(initial, off),
  });
  await view.findByText("Agent commands are off");
  fireEvent.click(view.getByRole("button", { name: "Turn on" }));
  await waitFor(() => expect(kinds(send)).toContain("saveSettings"));
  expect(
    send.mock.calls.find(([r]) => r.kind === "saveSettings")![0],
  ).toMatchObject({ team: { ...off, mcp: true } });
  cleanup();
  const readOnly = await mount({
    initial: {
      ...initial,
      canStart: false,
      canManage: false,
      coordinatorState: { ...runningState, canStop: false },
    },
    props: { activePane: 4 },
  });
  expect(readOnly.view.getByText("Agent commands are off")).toBeTruthy();
  expect(readOnly.view.queryByRole("button", { name: "Turn on" })).toBeNull();
  await openMore(readOnly.view);
  for (const name of ["Stop...", "Replace...", "Unbind"])
    expect(
      (await screen.findByRole("menuitem", { name })).matches(
        ":disabled, [aria-disabled=true], [data-disabled]",
      ),
    ).toBe(true);
});

it("shows the coordinator agent with its icon", async () => {
  const { view } = await mount({
    initial: { runs: [], canStart: true, lastProvider: "claude" },
  });
  const agent = view.getByRole("button", {
    name: "Coordinator agent Claude",
  });
  // The agent's icon and the chevron.
  expect(agent.querySelectorAll("svg")).toHaveLength(2);
});

it("shows no approval mode on an old host", async () => {
  const { view } = await mount({
    initial: {
      runs: [],
      canManage: true,
      coordinator: 4,
      coordinatorName: "lead",
    },
  });
  expect(view.queryByRole("button", { name: /^Worker approval/ })).toBeNull();
});

it("shows one reach notice for the coordinator in its state and none while waiting", async () => {
  const open = (patch: Partial<CoordinatorState>) =>
    mount({
      initial: {
        runs: [],
        canManage: true,
        coordinatorState: {
          ...runningState,
          provider: "codex",
          ...patch,
        },
      },
    });
  const stopped = await open({ reach: "stopped_early" });
  expect(
    stopped.view.getByText(
      "Codex stopped right after it started. Its terminal shows why; an update may help.",
    ),
  ).toBeTruthy();
  cleanup();
  const missing = await open({ reach: "missing" });
  const line = missing.view.getByText(MISSING_NOTICE);
  expect(line.getAttribute("role")).toBe("status");
  expect(line.getAttribute("aria-live")).toBe("polite");
  expect(line.className).toContain("break-words");
  cleanup();
  const taken = await open({
    reach: "missing",
    byHand: true,
    canStop: false,
  });
  expect(taken.view.getByText(TAKEN_OVER_NOTICE)).toBeTruthy();
  expect(taken.view.queryByText(MISSING_NOTICE)).toBeNull();
  expect(taken.view.getAllByRole("status")).toHaveLength(1);
  cleanup();
  for (const reach of ["waiting", "connected"] as const) {
    const quiet = await open({ reach });
    expect(quiet.view.queryByText(MISSING_NOTICE)).toBeNull();
    expect(quiet.view.queryByText(TAKEN_OVER_NOTICE)).toBeNull();
    expect(quiet.view.queryByText(/stopped right after it started/)).toBeNull();
    cleanup();
  }
  const unknown = await open({});
  expect(unknown.view.queryByText(MISSING_NOTICE)).toBeNull();
  expect(unknown.view.queryByText(TAKEN_OVER_NOTICE)).toBeNull();
});

it("says that permission is missing only once the host has said so", async () => {
  let answer: (result: WorkerResult) => void = () => {};
  const reply = new Promise<WorkerResult>((resolve) => {
    answer = resolve;
  });
  const { view } = await mount({
    initial: {},
    handle: (request) => (request.kind === "list" ? reply : undefined),
  });
  const refusal = /You need permission to manage this Space/;
  expect(view.queryByText(refusal)).toBeNull();
  answer({ runs: [], canStart: false });
  expect(await view.findByText(refusal)).toBeTruthy();
});

it("says before the start that the chosen agent asks about the home folder", async () => {
  const hint = /includes your home folder/;
  const off = { runs: [], canManage: true, canStart: true };
  const home = await mount({ initial: { ...off, trustAsked: ["claude"] } });
  expect(home.view.getByText(hint).textContent).toBe(
    "This Space includes your home folder, so Claude will ask in its tab whether to trust it.",
  );
  home.view.unmount();
  const other = await mount({
    initial: { ...off, lastProvider: "codex", trustAsked: ["claude"] },
  });
  expect(other.view.queryByText(hint)).toBeNull();
});
