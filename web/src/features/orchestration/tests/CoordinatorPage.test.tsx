import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { flush, onCleanup } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import WorkerPanel, {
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

const runningState = {
  state: "running" as const,
  name: "lead",
  provider: "claude",
  tabId: 9,
  startedAt: Date.now() - 25 * 60_000,
  canStop: true,
};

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
  expect(fresh.view.queryByText("Let agents use Space tools to start and coordinate workers")).toBeNull();
  cleanup();
  const { view, send } = await mount({
    initial,
    handle: withTeam(initial, off),
  });
  await view.findByText("Let agents use Space tools to start and coordinate workers");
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
  expect(readOnly.view.queryByText("Let agents use Space tools to start and coordinate workers")).toBeNull();
  expect(readOnly.view.queryByRole("button", { name: "Turn on" })).toBeNull();
  expect(readOnly.view.queryByRole("button", { name: /More: lead/ })).toBeNull();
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

it("defaults to full access and saves Limited without losing team settings", async () => {
  const initial = { runs: [], canManage: true, mcp: true };
  const { view, send } = await mount({ initial, handle: withTeam(initial, storedTeam) });
  const access = view.getByRole("button", { name: /^Access/ });
  expect(access.textContent).toBe("Full access");
  fireEvent.click(access);
  flush();
  await vi.dynamicImportSettled();
  flush();
  fireEvent.keyDown(await screen.findByRole("option", { name: "Limited" }), { key: "Enter" });
  await waitFor(() => expect(kinds(send)).toContain("saveSettings"));
  expect(send.mock.calls.find(([r]) => r.kind === "saveSettings")![0]).toMatchObject({
    team: { ...storedTeam, access: "limited" },
  });
});
