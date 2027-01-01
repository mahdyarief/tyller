import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush, onCleanup } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ApprovalBar, { type ApprovalBarProps } from "../ApprovalBar";
import { SENT_KEYS } from "../approveGroup";
import { TOOLS_NOTICE } from "../TaskRow";
import WorkerPanel, {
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
      command: "claude",
      enabled: true,
      workspaceCommands: {},
    },
    {
      id: "codex",
      icon: "codex",
      label: "Codex",
      command: "codex",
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

const member = (i: number, patch: Record<string, unknown> = {}) => ({
  provider: i === 1 ? "claude" : "codex",
  tabName: i === 1 ? "backend" : "tests",
  title: i === 1 ? "Fix CSV" : "Add tests",
  brief: i === 1 ? "Do part 1\nOnly src" : "Do part 2\nOnly tests",
  model: `opus-${i}`,
  command: `${i === 1 ? "claude" : "codex"} --go`,
  ...patch,
});

const withDisplayFields = <T extends object>(member: T) => ({
  ...member,
  ...DISPLAY_FIELDS,
});

const proposals = (n: number) =>
  Array.from({ length: n }, (_, index) => ({
    id: `p${index + 1}`,
    member: member(index + 1),
  }));

async function mountBar(
  options: {
    initial?: WorkerResult;
    handle?: Handle;
    props?: Partial<ApprovalBarProps>;
  } = {},
) {
  const initial = options.initial ?? { runs: [] };
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
    async (request) => {
      refuseUnknown(request);
      const custom = options.handle?.(request);
      if (custom !== undefined) return await custom;
      if (request.kind === "list") return initial;
      return { runs: initial.runs ?? [] };
    },
  );
  const focus = vi.fn();
  const view = render(() => (
    <ApprovalBar
      spaceId="A"
      activationEpoch={1}
      bootId={boot}
      send={send}
      focus={focus}
      {...options.props}
    />
  ));
  flush();
  await settle();
  return { view, send, focus, initial };
}

type Mounted = Awaited<ReturnType<typeof mountBar>>;
const kinds = (send: Mounted["send"]) =>
  send.mock.calls.map(([request]) => request.kind);

it("shows a two-line proposal summary with at most four and N more", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    coordinatorState: { state: "running", name: "coordinator" },
    proposals: proposals(5),
    canAllow: true,
    approval: "ask",
    canSetApproval: true,
  };
  const { view } = await mountBar({ initial });
  expect(view.getByText("coordinator wants 4 workers")).toBeTruthy();
  expect(
    view.getByText("backend (Claude), tests (Codex), tests (Codex), tests (Codex) and 1 more"),
  ).toBeTruthy();
  expect(view.getByRole("button", { name: "Approve 4" })).toBeTruthy();
  expect(view.queryByText("Do part 1\nOnly src")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  expect(view.getByText("Fix CSV")).toBeTruthy();
  expect(view.getAllByText(/runs:/).length).toBeGreaterThan(0);
  expect(view.getByText("claude --go")).toBeTruthy();
  expect(view.getByText(/Do part 1/)).toBeTruthy();
});

it("warns before approving two workers in the shared Space folder", async () => {
  const { view, send } = await mountBar({
    initial: {
      runs: [],
      canManage: true,
      coordinatorName: "Coordinator chat",
      proposals: proposals(2).map((p) => ({
        ...p,
        member: { ...p.member, placement: "shared" },
      })),
    },
  });
  expect(view.getByText(/share the Space folder and can edit the same files/)).toBeTruthy();
  expect(view.getByRole("button", { name: "Approve 2" })).toBeTruthy();
  expect(kinds(send)).not.toContain("claimProposals");
});

it("claims, reserves and approves a group once on two fast clicks", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    coordinatorState: { state: "running", name: "coordinator" },
    proposals: proposals(2).map((p) => ({
      ...p,
      member: withDisplayFields(p.member),
    })),
  };
  const shown = proposals(2).map((p) => withDisplayFields(p.member));
  const reserved = shown.map((m) => ({ ...m }));
  const { view, send } = await mountBar({
    initial,
    handle: (request) =>
      request.kind === "list"
        ? initial
        : request.kind === "claimProposals"
          ? { runs: [], members: shown }
          : request.kind === "reserve"
            ? {
                runs: [],
                approvalId: "ticket",
                briefs: shown.map((m) => m.brief),
                members: reserved,
              }
            : request.kind === "approve"
              ? {
                  runs: [
                    {
                      runId: "r1",
                      tabName: "backend",
                      status: "running",
                      revision: 1,
                      canTakeover: false,
                    },
                  ],
                }
              : { runs: [] },
  });
  const approve = view.getByRole("button", { name: "Approve 2" });
  fireEvent.click(approve);
  fireEvent.click(approve);
  await waitFor(() => expect(kinds(send)).toContain("approve"));
  expect(kinds(send).filter((kind) => kind === "claimProposals")).toHaveLength(
    1,
  );
  expect(kinds(send).filter((kind) => kind === "reserve")).toHaveLength(1);
  expect(kinds(send).filter((kind) => kind === "approve")).toHaveLength(1);
  expect(
    send.mock.calls.find(([r]) => r.kind === "claimProposals")![0],
  ).toMatchObject({
    kind: "claimProposals",
    spaceId: "A",
    ids: ["p1", "p2"],
  });
  const reserve = send.mock.calls.find(([r]) => r.kind === "reserve")![0];
  expect(reserve).toMatchObject({ kind: "reserve" });
  const approved = send.mock.calls.find(([r]) => r.kind === "approve")![0];
  expect(approved).toMatchObject({
    kind: "approve",
    approvalId: "ticket",
    requestId: (reserve as { requestId: string }).requestId,
  });
  // Reserve and approve send only the keys the host's Member knows.
  const keys = shown.map((m) => HOST_KEYS.filter((key) => key in m).sort());
  for (const request of [reserve, approved])
    expect(
      (request as { members: object[] }).members.map((m) =>
        Object.keys(m).sort(),
      ),
    ).toEqual(keys);
});

it("sends exactly the fields of the host's Member", () => {
  expect(HOST_KEYS).toContain("tabName");
  expect([...SENT_KEYS].sort()).toEqual([...HOST_KEYS].sort());
});

it.each([
  ["command", { command: "claude --yolo" }, "claude --yolo"],
  ["text", { brief: "New task text" }, "New task text"],
  ["tools", { tools: true }, TOOLS_NOTICE],
  [
    "conversation",
    {
      conversation: "new",
      previous: "old",
      command: "claude --yolo",
      tools: true,
    },
    "Starts a new conversation. The worker does not remember the earlier task.",
  ],
  [
    "tab",
    { conversation: "new", previous: "old", sameTab: true },
    "Starts a new conversation. The worker does not remember the earlier task. Uses the tab of old.",
  ],
] as const)(
  "does not approve a changed %s after reserve and shows the new review",
  async (_name, change, expected) => {
    const shown = [member(1)];
    const initial: WorkerResult = {
      runs: [],
      canManage: true,
      proposals: [{ id: "p1", member: shown[0] }],
    };
    let approved = 0;
    const { view, send } = await mountBar({
      initial,
      handle: (request) => {
        if (request.kind === "list") return initial;
        if (request.kind === "claimProposals")
          return { runs: [], members: shown };
        if (request.kind === "reserve")
          return {
            runs: [],
            approvalId: "ticket",
            members: [{ ...shown[0], ...change }],
          };
        if (request.kind === "approve") {
          approved++;
          return { runs: [] };
        }
        return { runs: [] };
      },
    });
    fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
    await view.findByText(expected);
    expect(approved).toBe(0);
    expect(kinds(send)).not.toContain("approve");
    expect(view.getByText(/Changed since you saw it/)).toBeTruthy();
    fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
    await waitFor(() => expect(approved).toBe(1));
  },
);

it("declines the displayed ids", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    proposals: proposals(2),
  };
  const { view, send } = await mountBar({
    initial,
    handle: (request) =>
      request.kind === "list"
        ? initial
        : request.kind === "declineProposals"
          ? { runs: [] }
          : { runs: [] },
  });
  fireEvent.click(view.getByRole("button", { name: "Decline" }));
  await waitFor(() => expect(kinds(send)).toContain("declineProposals"));
  expect(
    send.mock.calls.find(([r]) => r.kind === "declineProposals")![0],
  ).toMatchObject({ kind: "declineProposals", ids: ["p1", "p2"] });
});

it("keeps allow off by default and sends the shown limits before approving", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    proposals: proposals(2),
    canAllow: true,
    approval: "ask",
    canSetApproval: true,
  };
  const shown = proposals(2).map((p) => p.member);
  const { view, send } = await mountBar({
    initial,
    props: { name: "shop-api" },
    handle: (request) =>
      request.kind === "list"
        ? initial
        : request.kind === "allowSession"
          ? {
              runs: [],
              allowed: {
                atOnce: 4,
                total: 10,
                used: 2,
                providers: ["claude", "codex"],
              },
            }
          : request.kind === "claimProposals"
            ? { runs: [], members: shown }
            : request.kind === "reserve"
              ? { runs: [], approvalId: "ticket", members: shown }
              : request.kind === "approve"
                ? { runs: [] }
                : { runs: [] },
  });
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  const allow = view.getByRole("checkbox", {
    name: /Allow for this session/,
  }) as HTMLInputElement;
  expect(allow.checked).toBe(false);
  expect(
    view.getByText(/4 at once, 10 in total, only in shop-api\. Ends/),
  ).toBeTruthy();
  expect(view.container.textContent).not.toContain("only in A");
  expect(view.getByText(/at your cost/)).toBeTruthy();
  fireEvent.click(allow);
  flush();
  expect(allow.checked).toBe(true);
  fireEvent.click(view.getByRole("button", { name: "Approve 2" }));
  await waitFor(() => expect(kinds(send)).toContain("approve"));
  const order = kinds(send);
  expect(order.indexOf("allowSession")).toBeLessThan(order.indexOf("approve"));
  expect(order.indexOf("allowSession")).toBeLessThan(
    order.indexOf("claimProposals"),
  );
  expect(
    send.mock.calls.find(([r]) => r.kind === "allowSession")![0],
  ).toMatchObject({
    kind: "allowSession",
    ids: ["p1", "p2"],
    atOnce: 4,
    total: 10,
  });
});

it("falls back to this Space when no Space name is passed", async () => {
  const { view } = await mountBar({
    initial: {
      runs: [],
      canManage: true,
      proposals: proposals(1),
      canAllow: true,
      approval: "ask",
      canSetApproval: true,
    },
  });
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  expect(view.getByText(/only in this Space\. Ends/)).toBeTruthy();
  expect(view.container.textContent).not.toContain("only in A");
});

it("hides allow in Always allow", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    proposals: proposals(1),
    canAllow: true,
    approval: "always",
    canSetApproval: true,
  };
  const { view } = await mountBar({ initial });
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  expect(
    view.queryByRole("checkbox", { name: /Allow for this session/ }),
  ).toBeNull();
});

it("shows one decision at a time: proposals before stops and questions", async () => {
  const initial: WorkerResult = {
    runs: [
      {
        runId: "q1",
        tabName: "asker",
        status: "question",
        revision: 1,
        canTakeover: false,
        report: "keep the CSV?",
      },
    ],
    canManage: true,
    proposals: proposals(1),
    stops: [{ id: "s1", runId: "r1", tabName: "qa", provider: "codex" }],
  };
  const { view } = await mountBar({ initial });
  expect(view.getByText("coordinator wants 1 worker")).toBeTruthy();
  expect(view.queryByText(/stop requested/)).toBeNull();
  expect(view.queryByText("keep the CSV?")).toBeNull();
  cleanup();
  const stop = await mountBar({
    initial: {
      runs: [],
      canManage: true,
      stops: [{ id: "s1", runId: "r1", tabName: "qa", provider: "codex" }],
    },
  });
  expect(stop.view.getByText("qa (Codex) · stop requested")).toBeTruthy();
  cleanup();
  const question = await mountBar({
    initial: {
      runs: [
        {
          runId: "q1",
          tabName: "asker",
          status: "question",
          revision: 1,
          canTakeover: false,
          report: "keep the CSV?",
          tabId: 5,
        },
      ],
      canManage: true,
    },
  });
  expect(question.view.getByText("asker asks")).toBeTruthy();
  expect(question.view.getByText("keep the CSV?")).toBeTruthy();
  fireEvent.click(question.view.getByRole("button", { name: "Open tab" }));
  expect(question.focus).toHaveBeenCalledWith(5);
});

it("says in one line why it asks", async () => {
  const why = "Worker approval is set to Ask first.";
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    proposals: proposals(2).map((p) => ({ ...p, why })),
  };
  const { view } = await mountBar({ initial });
  expect(view.getAllByText(why)).toHaveLength(1);
});

it("shows proposals from an old host without new fields", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    proposals: [
      {
        id: "p1",
        member: { provider: "claude", tabName: "backend", brief: "Do" },
      },
    ],
  };
  const { view } = await mountBar({ initial });
  expect(view.getByText("coordinator wants 1 worker")).toBeTruthy();
  expect(view.getByText("backend (Claude)")).toBeTruthy();
  expect(view.getByRole("button", { name: "Approve 1" })).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  expect(view.getByText("Do")).toBeTruthy();
});

it("does not take focus and is announced politely", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    proposals: proposals(1),
  };
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
    async (request) => (request.kind === "list" ? initial : { runs: [] }),
  );
  const view = render(() => (
    <div>
      <input aria-label="terminal" />
      <ApprovalBar spaceId="A" activationEpoch={1} bootId={boot} send={send} />
    </div>
  ));
  const terminal = view.getByLabelText("terminal") as HTMLInputElement;
  terminal.focus();
  flush();
  await settle();
  await view.findByText("coordinator wants 1 worker");
  expect(document.activeElement).toBe(terminal);
  expect(
    view.getByRole("region", { name: "Approval" }).getAttribute("aria-live"),
  ).toBe("polite");
});

it("holds claimed workers when reserve fails, also after the bar closed", async () => {
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    canStart: true,
    proposals: [{ id: "p1", member: member(1) }],
  };
  const shown = [member(1)];
  let claimed = false;
  let full = true;
  const onHold = vi.fn();
  const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
    async (request) => {
      if (request.kind === "list")
        return claimed ? { ...initial, proposals: [] } : initial;
      if (request.kind === "claimProposals") {
        claimed = true;
        return { runs: [], members: shown };
      }
      if (request.kind === "reserve") {
        if (full) throw new Error("limit_reached");
        return { runs: [], approvalId: "ticket", members: shown };
      }
      return { runs: [] };
    },
  );
  const open = async () => {
    const view = render(() => (
      <ApprovalBar
        spaceId="A"
        activationEpoch={1}
        bootId={boot}
        send={send}
        onHold={onHold}
      />
    ));
    flush();
    await settle();
    return view;
  };
  const bar = await open();
  fireEvent.click(bar.getByRole("button", { name: "Approve 1" }));
  expect((await bar.findByRole("alert")).textContent).toContain(
    "Four workers are already open",
  );
  expect(kinds(send)).not.toContain("approve");
  bar.unmount();
  // The app drops the bar, so the panel shows the held workers itself.
  expect(onHold).toHaveBeenLastCalledWith(expect.anything(), false);
  full = false;
  const panel = render(() => (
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
  // With the app's own bar there is only that one.
  const second = await open();
  expect(screen.getAllByRole("button", { name: "Approve 1" })).toHaveLength(1);
  second.unmount();
  flush();
  await settle();
  fireEvent.click(panel.getByRole("button", { name: "Approve 1" }));
  await waitFor(() => expect(kinds(send)).toContain("approve"));
  expect(kinds(send).filter((kind) => kind === "claimProposals")).toHaveLength(
    1,
  );
  await settle();
  expect(panel.queryByRole("button", { name: "Approve 1" })).toBeNull();
});

it("drops a group someone else took and reads the list again, keeping the error", async () => {
  let taken = false;
  const { view } = await mountBar({
    initial: {
      runs: [],
      canManage: true,
      coordinatorState: { state: "running", name: "coordinator" },
      proposals: proposals(2),
    },
    handle: (request) => {
      if (
        request.kind === "claimProposals" ||
        request.kind === "declineProposals"
      ) {
        taken = true;
        return Promise.reject(new Error("already claimed"));
      }
      if (request.kind === "list" && taken) return { runs: [], proposals: [] };
      return undefined;
    },
  });
  fireEvent.click(view.getByRole("button", { name: "Approve 2" }));
  flush();
  await settle();
  await settle();
  await settle();
  expect(view.queryByRole("button", { name: "Approve 2" })).toBeNull();
  expect((await view.findByRole("alert")).textContent).toContain(
    "Someone else is already answering this.",
  );
});

it("shows a new proposal after a failed claim and keeps the error", async () => {
  let taken = false;
  const fresh = member(1, {
    tabName: "fresh",
    title: "Fresh task",
    brief: "Do fresh",
  });
  const { view } = await mountBar({
    initial: {
      runs: [],
      canManage: true,
      proposals: proposals(1),
    },
    handle: (request) => {
      if (request.kind === "claimProposals") {
        taken = true;
        return Promise.reject(new Error("already claimed"));
      }
      if (request.kind === "list" && taken)
        return {
          runs: [],
          canManage: true,
          proposals: [{ id: "p9", member: fresh }],
        };
      return undefined;
    },
  });
  fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
  flush();
  await waitFor(() => expect(view.getByText("fresh (Claude)")).toBeTruthy());
  expect(view.getByRole("alert").textContent).toContain(
    "Someone else is already answering this.",
  );
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  expect(view.getByText("Do fresh")).toBeTruthy();
});

it("follows its Space after a switch and approves the new Space", async () => {
  const [space, setSpace] = createSignal("A");
  const send = vi.fn(
    async (request: WorkerRequest): Promise<WorkerResult> =>
      request.kind === "list"
        ? { runs: [], canManage: true, proposals: proposals(1) }
        : { runs: [] },
  );
  const view = render(() => (
    <ApprovalBar
      spaceId={space()}
      activationEpoch={1}
      bootId={boot}
      send={send}
    />
  ));
  flush();
  await settle();
  setSpace("B");
  flush();
  await settle();
  send.mockClear();
  fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
  flush();
  await settle();
  expect(send.mock.calls[0][0].spaceId).toBe("B");
});

it("approves nothing when the Space switches between claim and reserve", async () => {
  let finishReserve!: (result: WorkerResult) => void;
  const [space, setSpace] = createSignal("A");
  const shown = [member(1)];
  const send = vi.fn((request: WorkerRequest): Promise<WorkerResult> => {
    if (request.kind === "list")
      return Promise.resolve({
        runs: [],
        canManage: true,
        proposals: proposals(1),
      });
    if (request.kind === "claimProposals")
      return Promise.resolve({ runs: [], members: shown });
    if (request.kind === "reserve")
      return new Promise<WorkerResult>((resolve) => {
        finishReserve = resolve;
      });
    return Promise.resolve({ runs: [] });
  });
  const view = render(() => (
    <ApprovalBar
      spaceId={space()}
      activationEpoch={1}
      bootId={boot}
      send={send}
    />
  ));
  flush();
  await settle();
  fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
  await waitFor(() =>
    expect(send.mock.calls.map(([r]) => r.kind)).toContain("reserve"),
  );
  setSpace("B");
  flush();
  await settle();
  finishReserve({ runs: [], approvalId: "ticket", members: shown });
  await settle();
  await settle();
  const kindsSent = send.mock.calls.map(([r]) => r.kind);
  expect(kindsSent).not.toContain("approve");
  expect(
    send.mock.calls.some(
      ([r]) => r.kind === "cancel" && r.approvalId === "ticket",
    ),
  ).toBe(true);
});

it("sends the shown commands with allowSession and approves nothing changed", async () => {
  const { view, send } = await mountBar({
    initial: {
      runs: [],
      canManage: true,
      proposals: proposals(1),
      canAllow: true,
      approval: "ask",
    },
    handle: (request) => {
      if (request.kind === "allowSession")
        return {
          runs: [],
          allowed: {
            atOnce: 4,
            total: 10,
            used: 0,
            providers: ["claude"],
          },
        };
      if (request.kind === "claimProposals")
        return {
          runs: [],
          members: [member(1, { command: "claude --other" })],
        };
      if (request.kind === "reserve")
        return {
          runs: [],
          approvalId: "a1",
          members: [member(1, { command: "claude --other" })],
        };
      return undefined;
    },
  });
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  fireEvent.click(view.getByRole("checkbox"));
  flush();
  fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
  flush();
  await settle();
  await settle();
  expect(kinds(send)).not.toContain("approve");
  const allow = send.mock.calls
    .map(([r]) => r)
    .find((r) => r.kind === "allowSession");
  expect(allow).toMatchObject({
    kind: "allowSession",
    ids: ["p1"],
    commands: ["claude --go"],
  });
});

it("reads the list again and shows the new command after stale_context", async () => {
  let stale = false;
  const fresh = member(1, { command: "claude --new" });
  const { view, send } = await mountBar({
    initial: {
      runs: [],
      canManage: true,
      proposals: proposals(1),
      canAllow: true,
      approval: "ask",
    },
    handle: (request) => {
      if (request.kind === "allowSession") {
        stale = true;
        return Promise.reject(new Error("stale_context"));
      }
      if (request.kind === "list" && stale)
        return {
          runs: [],
          canManage: true,
          canAllow: true,
          approval: "ask",
          proposals: [{ id: "p1", member: fresh }],
        };
      if (
        request.kind === "claimProposals" ||
        request.kind === "reserve" ||
        request.kind === "approve"
      )
        return Promise.reject(new Error("should not be sent"));
      return undefined;
    },
  });
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  fireEvent.click(view.getByRole("checkbox"));
  flush();
  fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
  flush();
  await waitFor(() =>
    expect(
      kinds(send).filter((kind) => kind === "list").length,
    ).toBeGreaterThan(1),
  );
  await settle();
  expect(kinds(send)).not.toContain("claimProposals");
  expect(kinds(send)).not.toContain("reserve");
  expect(kinds(send)).not.toContain("approve");
  expect(view.queryByRole("alert")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  expect(view.getByText("claude --new")).toBeTruthy();
  expect(view.queryByText("claude --go")).toBeNull();
});

it.each(["open", "closed", "never"] as const)(
  "keeps the first shown conversation when another list arrives (%s) and asks again after reserve",
  async (details) => {
    const oldMember = member(1, { conversation: "new", previous: "old" });
    const newMember = member(1, {
      conversation: "continues",
      previous: "old",
    });
    let current = oldMember;
    const initial: WorkerResult = {
      runs: [],
      canManage: true,
      proposals: [{ id: "p1", member: oldMember }],
    };
    let approved = 0;
    const { view, send } = await mountBar({
      initial,
      handle: (request) => {
        if (request.kind === "list")
          return {
            ...initial,
            proposals: [{ id: "p1", member: current }],
          };
        if (request.kind === "claimProposals")
          return { runs: [], members: [oldMember] };
        if (request.kind === "reserve")
          return { runs: [], approvalId: "ticket", members: [current] };
        if (request.kind === "approve") {
          approved++;
          return { runs: [] };
        }
        return { runs: [] };
      },
    });
    if (details === "open") {
      fireEvent.click(view.getByRole("button", { name: "Details" }));
      flush();
      expect(view.getByText(/Starts a new conversation/)).toBeTruthy();
    }
    if (details === "closed") {
      fireEvent.click(view.getByRole("button", { name: "Details" }));
      flush();
      fireEvent.click(view.getByRole("button", { name: "Details" }));
      flush();
    }
    current = newMember;
    topics.publish({ activationEpoch: 1, revision: 2 });
    await settle();
    await settle();
    if (details === "open") {
      expect(view.getByText(/Starts a new conversation/)).toBeTruthy();
      expect(view.queryByText(/Continues the old conversation/)).toBeNull();
    }
    if (details === "closed") {
      fireEvent.click(view.getByRole("button", { name: "Details" }));
      flush();
      expect(view.getByText(/Starts a new conversation/)).toBeTruthy();
      expect(view.queryByText(/Continues the old conversation/)).toBeNull();
      fireEvent.click(view.getByRole("button", { name: "Details" }));
      flush();
    }
    fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
    await view.findByText(
      "Changed since you saw it. Review again before approving.",
    );
    expect(approved).toBe(0);
    await view.findByText(/Continues the old conversation of old/);
    fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
    await waitFor(() => expect(approved).toBe(1));
    expect(kinds(send).filter((kind) => kind === "approve")).toHaveLength(1);
    expect(kinds(send).filter((kind) => kind === "reserve")).toHaveLength(1);
  },
);

it("sends the first shown commands with Allow for this session after the list changes", async () => {
  const oldMember = member(1, { command: "claude --go" });
  const newMember = member(1, { command: "claude --new" });
  let current = oldMember;
  const initial: WorkerResult = {
    runs: [],
    canManage: true,
    proposals: [{ id: "p1", member: oldMember }],
    canAllow: true,
    approval: "ask",
    canSetApproval: true,
  };
  let approved = 0;
  const { view, send } = await mountBar({
    initial,
    handle: (request) => {
      if (request.kind === "list")
        return { ...initial, proposals: [{ id: "p1", member: current }] };
      if (request.kind === "allowSession")
        return {
          runs: [],
          allowed: { atOnce: 3, total: 10, used: 0, providers: ["claude"] },
        };
      if (request.kind === "claimProposals")
        return { runs: [], members: [current] };
      if (request.kind === "reserve")
        return { runs: [], approvalId: "ticket", members: [current] };
      if (request.kind === "approve") {
        approved++;
        return { runs: [] };
      }
      return { runs: [] };
    },
  });
  fireEvent.click(view.getByRole("button", { name: "Details" }));
  flush();
  fireEvent.click(view.getByRole("checkbox"));
  flush();
  current = newMember;
  topics.publish({ activationEpoch: 1, revision: 2 });
  await settle();
  await settle();
  expect(view.getByText("claude --go")).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
  await view.findByText(
    "Changed since you saw it. Review again before approving.",
  );
  expect(approved).toBe(0);
  expect(
    send.mock.calls.find(([r]) => r.kind === "allowSession")![0],
  ).toMatchObject({
    kind: "allowSession",
    ids: ["p1"],
    commands: ["claude --go"],
  });
  await view.findByText(/claude --new/);
  fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
  await waitFor(() => expect(approved).toBe(1));
});

it.each(["decline", "approve"] as const)(
  "takes %s again for a failed group and shows the next proposal with plain words",
  async (action) => {
    const first = member(1, {
      tabName: "deaf-next",
      title: "Second task",
      brief: "Second task",
      ...DISPLAY_FIELDS,
    });
    const next = member(2, {
      tabName: "fresh",
      title: "Fresh task",
      brief: "Do fresh",
      command: "codex",
    });
    const initial: WorkerResult = {
      runs: [],
      canManage: true,
      canStart: true,
      canAllow: true,
      approval: "ask",
      canSetApproval: true,
      coordinatorState: { state: "running", name: "coordinator" },
      proposals: [{ id: "p1", member: first }],
    };
    let failed = false;
    const send = vi.fn<(r: WorkerRequest) => Promise<WorkerResult>>(
      async (request) => {
        refuseUnknown(request);
        if (request.kind === "list") {
          if (failed)
            return { ...initial, proposals: [{ id: "p2", member: next }] };
          return initial;
        }
        if (request.kind === "claimProposals")
          return { runs: [], members: [first] };
        if (request.kind === "reserve") {
          if (failed)
            return { runs: [], approvalId: "manual-ticket", members: [first] };
          return { runs: [], approvalId: "bad", members: [first] };
        }
        if (request.kind === "approve") {
          if (request.approvalId === "bad") {
            failed = true;
            throw new Error("launch_failed");
          }
          return { runs: [] };
        }
        return { runs: [] };
      },
    );
    const view = render(() => (
      <ApprovalBar
        spaceId="A"
        activationEpoch={1}
        bootId={boot}
        send={send}
        focus={vi.fn()}
      />
    ));
    flush();
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
    const alert = await view.findByRole("alert");
    expect(alert.textContent).toContain(
      "Open the task in Agents and try again",
    );
    expect(alert.textContent).not.toContain("launch_failed");
    await waitFor(() => expect(view.queryByText("fresh (Codex)")).toBeNull());
    if (action === "approve") {
      fireEvent.click(view.getByRole("button", { name: "Approve 1" }));
      await waitFor(() =>
        expect(
          send.mock.calls.some(
            ([r]) => r.kind === "approve" && r.approvalId === "manual-ticket",
          ),
        ).toBe(true),
      );
    } else {
      fireEvent.click(view.getByRole("button", { name: "Decline" }));
      // The host has no proposal left for claimed workers.
      expect(kinds(send)).not.toContain("declineProposals");
    }
    await view.findByText("fresh (Codex)");
    expect(view.queryByRole("alert")).toBeNull();
  },
);

it("stacks the summary above the buttons below sm and keeps them beside at sm", async () => {
  const { view } = await mountBar({
    initial: {
      runs: [],
      canManage: true,
      coordinatorState: { state: "running", name: "coordinator" },
      proposals: proposals(2),
    },
  });
  const text = view.getByText("coordinator wants 2 workers").parentElement!;
  const row = text.parentElement!;
  expect(row.className).toContain("flex-col");
  expect(row.className).toContain("sm:flex-row");
  expect(text.className).toContain("w-full");
  expect(text.className).toContain("sm:flex-1");
});

it("adds the tools line to the details only when the member has tools", async () => {
  const withTools = { ...member(1), tools: true };
  const shown = await mountBar({
    initial: {
      runs: [],
      proposals: [{ id: "p1", member: withTools }],
    },
  });
  fireEvent.click(shown.view.getByRole("button", { name: "Details" }));
  flush();
  expect(shown.view.getByText(TOOLS_NOTICE)).toBeTruthy();
  cleanup();
  const without = await mountBar({
    initial: {
      runs: [],
      proposals: [{ id: "p1", member: member(1) }],
    },
  });
  fireEvent.click(without.view.getByRole("button", { name: "Details" }));
  flush();
  expect(without.view.queryByText(TOOLS_NOTICE)).toBeNull();
});

it("says before approving which of the workers ask about the home folder", async () => {
  const hint = /includes your home folder/;
  const initial = { runs: [], canManage: true, proposals: proposals(2) };
  const one = await mountBar({ initial: { ...initial, trustAsked: ["claude"] } });
  expect(one.view.getByText(hint).textContent).toContain("so Claude will ask in its tab");
  one.view.unmount();
  boot = `boot-${++boots}`;
  const both = await mountBar({
    initial: { ...initial, trustAsked: ["claude", "codex"] },
  });
  expect(both.view.getByText(hint).textContent).toContain(
    "so Claude and Codex will ask in their tabs",
  );
  both.view.unmount();
  boot = `boot-${++boots}`;
  const none = await mountBar({ initial: { ...initial, trustAsked: [] } });
  expect(none.view.getByText("coordinator wants 2 workers")).toBeTruthy();
  expect(none.view.queryByText(hint)).toBeNull();
});

it("shows the reviewed branch, base, path and dirty warning without sending paths back", async () => {
  const checkout = {
    task: 42, path: "/projects/atlas-61d9/t42", branch: "tyller/t42",
    base: "abc123456789", integrationRef: "refs/heads/main", dirty: true, lowDisk: true, state: "review",
  };
  const item = { ...member(1), checkout, task: 42 };
  const { view } = await mountBar({
    initial: { runs: [], proposals: [{ id: "p1", member: item }] },
  });
  expect(view.getByText("tyller/t42")).toBeTruthy();
  expect(view.getByText(/Base abc1234567/)).toBeTruthy();
  expect(view.getByText(checkout.path)).toBeTruthy();
  expect(view.getByText(/Uncommitted changes/)).toBeTruthy();
  expect(view.getByText(/Less than 1 GiB/)).toBeTruthy();
  expect(SENT_KEYS).not.toContain("checkout");
});
