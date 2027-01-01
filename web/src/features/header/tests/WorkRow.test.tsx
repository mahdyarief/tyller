import type { AgentEntity, AgentsSummary, WorkNotice } from "@/core/commands";
import { workNotices } from "@/features/agents/workNotices";
import { NotificationBell } from "@/features/header/NotificationBell";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  agentAcknowledge: vi.fn().mockResolvedValue(null),
  agentHooksStatus: vi.fn().mockResolvedValue(false),
  agentDecisionRespond: vi.fn(),
  coordinatorChat: vi.fn().mockResolvedValue({ kind: "accepted" }),
}));
vi.mock("@/core/commands", () => ({ commands: native }));
vi.mock("@/core/bindings", () => ({ commands: native }));

const row = (over: Partial<WorkNotice> = {}): WorkNotice => ({
  id: "task:a:1",
  spaceId: "a",
  spaceName: "Alpha",
  activationEpoch: 4,
  task: 1,
  revision: 3,
  title: "Fix the login",
  note: "Two ways",
  label: "Needs you",
  kind: "attention",
  group: "needs",
  agent: "worker",
  provider: "codex",
  question: null,
  leafId: null,
  at: Date.now() - 5 * 60_000,
  read: false,
  ...over,
});

const reply = row({
  id: "chat:b",
  spaceId: "b",
  spaceName: "Beta",
  task: null,
  title: "Write the notes",
  label: "Replied",
  kind: "finished",
  group: "new",
  provider: "claude",
});

const summary = (over: Partial<AgentsSummary> = {}): AgentsSummary => ({
  activeCount: 0,
  badge: 0,
  waitingCount: 0,
  unreadCount: 0,
  attentionQueue: [],
  nextWaiting: null,
  awaySince: null,
  mutedAgents: [],
  history: [],
  ...over,
});

async function open(
  over: Partial<AgentsSummary>,
  entities: AgentEntity[] = [],
) {
  render(() => (
    <NotificationBell
      summary={summary(over)}
      entities={entities}
      onActivate={vi.fn()}
    />
  ));
  fireEvent.click(screen.getByRole("button", { name: "Agent notifications" }));
  await screen.findByText("Notifications");
}

beforeEach(() => {
  native.agentAcknowledge.mockClear();
  native.coordinatorChat.mockClear();
});
afterEach(() => {
  cleanup();
  workNotices.open = undefined;
  workNotices.spaceOf = undefined;
});

it("groups the work and says what, where, who and when", async () => {
  await open({ work: [row(), reply] });
  const needs = screen.getByRole("region", { name: "Needs you" });
  const fresh = screen.getByRole("region", { name: "New" });
  expect(needs.textContent).toContain("Fix the login");
  expect(needs.textContent).toMatch(/5m agoNeeds you· Alpha · Codex/);
  expect(fresh.textContent).toContain("Write the notes");
  expect(fresh.textContent).toMatch(
    /Replied· Beta · Coordinator · Claude Code/,
  );
});

it("opens the row in its Space, closes the bell and dismisses by id", async () => {
  const opened = vi.fn();
  workNotices.open = opened;
  await open({ work: [row(), reply] });
  const fresh = within(screen.getByRole("region", { name: "New" }));
  fireEvent.click(fresh.getByRole("button", { name: "Dismiss notification" }));
  expect(native.agentAcknowledge).toHaveBeenLastCalledWith({
    kind: "dismiss-work",
    id: "chat:b",
    version: {
      spaceId: "b",
      activationEpoch: 4,
      chatId: null,
      task: null,
      revision: 3,
      kind: "finished",
      leafId: null,
      at: reply.at,
      questionRevision: null,
    },
  });
  fireEvent.click(fresh.getByRole("button", { name: /Write the notes/ }));
  expect(opened.mock.calls[0][0]).toMatchObject({ spaceId: "b", task: null });
  await waitFor(() => expect(screen.queryByText("Notifications")).toBeNull());
});

it("counts what needs the person apart from what finished", () => {
  render(() => (
    <NotificationBell
      summary={summary({ badge: 5, needs: 2 })}
      onActivate={vi.fn()}
    />
  ));
  const bell = screen.getByRole("button", { name: "Agent notifications" });
  expect(bell.title).toBe("Agent notifications · 2 need you · 3 finished");
  expect(
    [...bell.querySelectorAll("span")].map((el) => el.textContent),
  ).toEqual(["2", ""]);
});

it("answers a question with options from the row", async () => {
  const question = {
    revision: 3,
    question: "Which one?",
    choices: ["Tokens", "Cookies"],
    recommended: "Tokens",
    confirm: false,
  };
  await open({ work: [row({ question })] });
  expect(screen.queryByText("Which one?")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Review decision" }));
  fireEvent.click(await screen.findByRole("button", { name: "Cookies" }));
  flush();
  expect(native.coordinatorChat).not.toHaveBeenCalledWith(
    expect.objectContaining({
      action: expect.objectContaining({ kind: "answerTask" }),
    }),
  );
  fireEvent.click(screen.getByRole("button", { name: /^Send answer/ }));
  await waitFor(() =>
    expect(native.coordinatorChat).toHaveBeenCalledWith({
      spaceId: "a",
      activationEpoch: 4,
      action: {
        kind: "answerTask",
        task: 1,
        revision: 3,
        text: "Cookies",
        close: false,
      },
    }),
  );
});

it("shows a worker's terminal only as its task", async () => {
  const session = {
    ptyId: 1,
    agent: "codex",
    state: "needs-input",
    pendingPermissions: [],
  } as unknown as NonNullable<AgentEntity["session"]>;
  const entity = { tabId: 2, leafId: 7, activity: "attention", session };
  await open({ work: [row({ leafId: 7 })] }, [entity as AgentEntity]);
  expect(screen.queryByRole("button", { name: "Codex waiting" })).toBeNull();
  expect(screen.getByText("Fix the login")).toBeTruthy();
});

it("names the Space of a terminal line", async () => {
  workNotices.spaceOf = (tab) => (tab === 9 ? "Gamma" : undefined);
  await open({
    history: [
      {
        source: "terminal",
        agent: "claude",
        kind: "finished",
        tabId: 9,
        leafId: 1,
        id: "n1",
        at: Date.now(),
        read: true,
        group: "new",
        muted: false,
        title: "Claude Code finished",
        body: null,
      },
    ],
  });
  expect(screen.getByText(/Gamma · just now/)).toBeTruthy();
});

it("switches the updates off for every Space", async () => {
  await open({});
  fireEvent.click(screen.getByRole("button", { name: /Agent alerts/ }));
  const toggle = await screen.findByRole("switch", {
    name: "Coordinator and task updates",
  });
  expect((toggle as HTMLInputElement).checked).toBe(true);
  fireEvent.click(toggle);
  expect(native.agentAcknowledge).toHaveBeenLastCalledWith({
    kind: "mute-work",
    muted: true,
  });
});

it("keeps the panel inside a 360 px phone", async () => {
  await open({ work: [row({ title: "A long title ".repeat(20) })] });
  const panel = screen.getByRole("dialog");
  expect(panel.className).toContain("w-[min(22rem,calc(100vw-16px))]");
  expect(screen.getByText(/A long title/).className).toContain("line-clamp-2");
});

it("answers matching task numbers in two Spaces without navigating", async () => {
  const opened = vi.fn();
  workNotices.open = opened;
  const question = {
    question: "Proceed?",
    choices: ["Proceed"],
    revision: 4,
    confirm: false,
  };
  await open({
    work: [
      row({ revision: 5, question }),
      row({
        id: "task:b:1",
        spaceId: "b",
        spaceName: "Beta",
        activationEpoch: 6,
        revision: 7,
        question: { ...question, revision: 8 },
      }),
    ],
  });
  for (const answer of screen.getAllByRole("button", { name: "Review decision" })) {
    fireEvent.click(answer);
    const container = answer.closest<HTMLElement>("[data-work]");
    if (!container) throw new Error("Missing work row");
    fireEvent.click(
      await within(container).findByRole("button", { name: "Proceed" }),
    );
    flush();
    fireEvent.click(
      within(container).getByRole("button", { name: /^Send answer/ }),
    );
  }
  await waitFor(() => expect(native.coordinatorChat).toHaveBeenCalledTimes(2));
  expect(
    native.coordinatorChat.mock.calls.map(([request]) => [
      request.spaceId,
      request.activationEpoch,
      request.action.task,
      request.action.revision,
    ]),
  ).toEqual([
    ["a", 4, 1, 5],
    ["b", 6, 1, 7],
  ]);
  expect(opened).not.toHaveBeenCalled();
});

it("opens a restored question's task without offering a cached answer", async () => {
  const saved = row({ restoredQuestionRevision: 2 });
  const opened = vi.fn();
  workNotices.open = opened;
  await open({ work: [saved] });
  expect(screen.queryByRole("button", { name: "Review decision" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: /Fix the login/ }));
  expect(opened).toHaveBeenCalledExactlyOnceWith(saved);
  expect(native.coordinatorChat).not.toHaveBeenCalled();
});

it("opens a whole question group from one notification without a legacy answer editor", async () => {
  const question = {
    revision: 2,
    question: "Export options?",
    choices: [],
    confirm: false,
    remaining: 2,
  };
  const saved = row({ question, label: "2 questions left" });
  const opened = vi.fn();
  workNotices.open = opened;
  await open({ work: [saved] });
  expect(screen.queryByRole("button", { name: "Review decision" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: /2 questions left/ }));
  expect(opened).toHaveBeenCalledExactlyOnceWith(saved);
  expect(native.coordinatorChat).not.toHaveBeenCalled();
});

it("retires the old dismiss button if a new result takes its slot mid-press", async () => {
  const [work, setWork] = createSignal<WorkNotice[]>([
    { ...reply, chatId: "base", revision: 17 },
  ]);
  render(() => (
    <NotificationBell
      summary={summary({ work: work() })}
      entities={[]}
      onActivate={vi.fn()}
    />
  ));
  fireEvent.click(screen.getByRole("button", { name: "Agent notifications" }));
  const old = await screen.findByRole("button", {
    name: "Dismiss notification",
  });
  fireEvent.pointerDown(old);
  setWork([{ ...reply, chatId: "side", revision: 26 }]);
  flush();
  expect(old.isConnected).toBe(false);
  fireEvent.pointerUp(old);
  expect(
    native.agentAcknowledge.mock.calls.some(([a]) => a.kind === "dismiss-work"),
  ).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Dismiss notification" }));
  expect(native.agentAcknowledge).toHaveBeenLastCalledWith(
    expect.objectContaining({
      kind: "dismiss-work",
      version: expect.objectContaining({ revision: 26, chatId: "side" }),
    }),
  );
});

it("counts decisions and failures apart, as Tasks and the Board do", () => {
  const view = render(() => (
    <NotificationBell
      summary={summary({
        badge: 3,
        needs: 3,
        work: [
          row(),
          row({ id: "task:a:2", task: 2 }),
          row({ id: "task:a:3", task: 3, kind: "error", label: "Failed" }),
        ],
      })}
      onActivate={vi.fn()}
    />
  ));
  const bell = view.getByRole("button", { name: "Agent notifications" });
  expect(bell.title).toBe("Agent notifications · 2 need you · 1 failed");
  expect(bell.textContent).toBe("2");
});
