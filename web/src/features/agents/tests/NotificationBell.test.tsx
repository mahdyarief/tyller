import type {
  AgentEntity,
  AgentState,
  AgentsSummary,
  PendingPermission,
} from "@/core/commands";
import { NotificationBell } from "@/features/header/NotificationBell";
import { cleanup, render, screen } from "@solidjs/testing-library";
import { createSignal, createStore, flush, reconcile } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  agentAcknowledge: vi.fn().mockResolvedValue(null),
  agentHooksStatus: vi.fn().mockResolvedValue(false),
  agentEnableHooks: vi.fn().mockResolvedValue(null),
  agentDecisionRespond: vi.fn(),
}));

vi.mock("@/core/commands", () => ({ commands: native }));

beforeEach(() => native.agentDecisionRespond.mockReset());
afterEach(cleanup);

const summary: AgentsSummary = {
  activeCount: 3,
  badge: 2,
  waitingCount: 2,
  unreadCount: 0,
  attentionQueue: [1],
  awaySince: null,
  mutedAgents: [],
  history: [],
};

const permission: PendingPermission = {
  requestId: "request-1",
  tool: "Read",
  inputPreview: "notes.txt",
  suggestions: [{ label: "Allow this directory" }],
  at: 4,
};

function agent(
  state: AgentState,
  permissions: PendingPermission[] = [],
): AgentEntity {
  return {
    tabId: 2,
    leafId: 3,
    activity: "attention",
    session: {
      ptyId: 1,
      agent: "codex",
      state,
      provenance: "hook",
      startedAt: 1,
      updatedAt: 4,
      stateSince: 4,
      runningTools: {},
      subagents: {},
      pendingPermissions: permissions,
      turn: 1,
    },
  };
}

async function openBell(
  state: AgentState = "needs-approval",
  requests = [permission],
) {
  const [entities, setEntities] = createSignal([agent(state, requests)]);
  const onActivate = vi.fn();
  render(() => (
    <NotificationBell
      summary={summary}
      entities={entities()}
      onActivate={onActivate}
    />
  ));
  screen.getByRole("button", { name: "Agent notifications" }).click();
  flush();
  await screen.findByRole("dialog");
  return { setEntities, onActivate };
}

it("renders session updates and activates the owning terminal", async () => {
  const { setEntities, onActivate } = await openBell();
  expect(screen.getByRole("button", { name: "Codex waiting" })).toBeDefined();
  setEntities([agent("done")]);
  flush();
  expect(screen.queryByText("Read needs approval")).toBeNull();
  screen.getByRole("button", { name: "Codex finished" }).click();
  flush();
  expect(onActivate).toHaveBeenCalledWith(2, 3);
  expect(screen.queryByRole("dialog")).toBeNull();
});

it.each([
  ["Allow once", { behavior: "allow" }],
  ["Deny", { behavior: "deny" }],
  ["Ask in terminal", { behavior: "ask" }],
  ["Allow this directory", { behavior: "allow", remember: 0 }],
])(
  "submits %s once and waits for Rust to remove the request",
  async (label, decision) => {
    native.agentDecisionRespond.mockResolvedValue(true);
    const { setEntities } = await openBell();
    expect(screen.getByText("notes.txt")).toBeDefined();
    const action = screen.getByRole<HTMLButtonElement>("button", {
      name: label,
    });
    action.focus();
    action.click();
    action.click();
    flush();
    expect(native.agentDecisionRespond).toHaveBeenCalledOnce();
    expect(native.agentDecisionRespond).toHaveBeenCalledWith(
      "request-1",
      decision,
    );
    expect(action.disabled).toBe(true);
    expect(document.activeElement).toBe(screen.getByRole("dialog"));

    setEntities([agent("needs-approval", [{ ...permission }])]);
    flush();
    expect(screen.getByRole("button", { name: label })).toBe(action);
    expect(action.disabled).toBe(true);
    await Promise.resolve();
    setEntities([agent("working")]);
    flush();
    expect(screen.queryByRole("button", { name: label })).toBeNull();
  },
);

it("directs a request without a broker ID to the terminal", async () => {
  await openBell("needs-approval", [{ ...permission, requestId: null }]);
  expect(screen.getByText("Respond in the terminal.")).toBeDefined();
  expect(screen.queryByRole("button", { name: "Allow once" })).toBeNull();
  expect(native.agentDecisionRespond).not.toHaveBeenCalled();
});

it("handles a command failure and a request that already ended", async () => {
  native.agentDecisionRespond.mockRejectedValueOnce(new Error("IPC"));
  native.agentDecisionRespond.mockResolvedValueOnce(false);
  await openBell();
  const deny = screen.getByRole<HTMLButtonElement>("button", { name: "Deny" });
  deny.click();
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Could not answer",
  );
  expect(deny.disabled).toBe(false);
  deny.click();
  expect(
    await screen.findByText("This request has already ended."),
  ).toBeDefined();
  expect(deny.disabled).toBe(true);
});

it("uses the Skip token returned for a paired browser and sends it back to Undo", async () => {
  native.agentAcknowledge.mockClear();
  native.agentAcknowledge.mockImplementation(async ({ kind }) =>
    kind === "skip" ? "issued-token" : null,
  );
  render(() => (
    <NotificationBell
      webDecisions={[]}
      summary={{
        ...summary,
        history: [
          {
            id: "n1",
            source: "terminal",
            agent: "codex",
            kind: "finished",
            tabId: 2,
            leafId: 3,
            title: "Codex finished",
            at: Date.now(),
            read: false,
            group: "new",
            muted: false,
          },
        ],
      }}
      onActivate={vi.fn()}
    />
  ));
  screen.getByRole("button", { name: "Agent notifications" }).click();
  (await screen.findByRole("button", { name: "Skip all" })).click();
  expect(native.agentAcknowledge).toHaveBeenCalledWith({
    kind: "read-history",
  });
  expect(native.agentAcknowledge).toHaveBeenCalledWith({ kind: "skip" });
  (await screen.findByRole("button", { name: "Undo" })).click();
  expect(native.agentAcknowledge).toHaveBeenCalledWith({
    kind: "undo",
    token: "issued-token",
  });
});

it("keeps each alert control in its own scrollable touch row", async () => {
  native.agentHooksStatus.mockResolvedValue(false);
  await openBell();
  const alerts = await screen.findByRole("button", { name: /Agent alerts/ });
  alerts.click();
  const list = alerts.closest(".overflow-y-auto");
  const enable = await screen.findAllByRole("button", { name: /^Enable / });
  expect(enable).toHaveLength(9);
  for (const button of enable) {
    expect(list?.contains(button)).toBe(true);
    expect(button.classList.contains("max-sm:min-h-11")).toBe(true);
    expect(button.classList.contains("pointer-coarse:min-h-11")).toBe(true);
  }
  screen.getByRole("button", { name: "Enable Gemini alerts" }).click();
  await screen.findByRole("switch", { name: "Gemini alerts" });
  expect(native.agentEnableHooks).toHaveBeenCalledExactlyOnceWith("gemini");
  const switches = screen.getAllByRole("switch");
  expect(switches).toHaveLength(2);
  for (const input of switches) {
    const track = input.closest('[data-slot="switch"]');
    expect(track?.classList.contains("static")).toBe(true);
    expect(track?.classList.contains("[&>input]:h-full")).toBe(true);
    expect(track?.classList.contains("[&>input]:w-11")).toBe(true);
    const row = track?.closest(".relative");
    expect(row?.classList.contains("max-sm:min-h-11")).toBe(true);
    expect(row?.classList.contains("pointer-coarse:min-h-11")).toBe(true);
    expect(row?.querySelectorAll("button, input")).toHaveLength(1);
  }
});

it("mutes an agent whose hooks are installed, and turns it on again", async () => {
  native.agentHooksStatus.mockImplementation(
    async (agent) => agent === "codex" || agent === "claude",
  );
  native.agentAcknowledge.mockReset().mockResolvedValue(null);
  const [mutedAgents, setMutedAgents] = createSignal(["claude"]);
  render(() => (
    <NotificationBell
      summary={{ ...summary, mutedAgents: mutedAgents() }}
      onActivate={vi.fn()}
    />
  ));
  screen.getByRole("button", { name: "Agent notifications" }).click();
  const count = await screen.findByText("1 on");
  const alerts = screen.getByRole("button", { name: /Agent alerts/ });
  expect(alerts.contains(count)).toBe(true);
  expect(alerts.classList.contains("text-popover-foreground")).toBe(true);
  expect(alerts.classList.contains("text-xs")).toBe(true);
  expect(alerts.classList.contains("h-7")).toBe(true);
  expect(alerts.classList.contains("max-sm:min-h-11")).toBe(true);
  expect(alerts.classList.contains("pointer-coarse:min-h-11")).toBe(true);
  expect(alerts.getAttribute("aria-expanded")).toBe("false");
  alerts.click();
  const codex = await screen.findByRole<HTMLInputElement>("switch", {
    name: "Codex alerts",
  });
  expect(alerts.getAttribute("aria-expanded")).toBe("true");
  expect(codex.checked).toBe(true);
  codex.click();
  expect(native.agentAcknowledge).toHaveBeenLastCalledWith({
    kind: "mute-agent",
    agent: "codex",
    muted: true,
  });
  // The switch follows the host.
  expect(codex.checked).toBe(true);
  await vi.waitFor(() => expect(codex.disabled).toBe(false));
  setMutedAgents(["codex"]);
  flush();
  expect(codex.checked).toBe(false);
  expect(screen.getByText("Muted")).toBeDefined();
  codex.click();
  expect(native.agentAcknowledge).toHaveBeenLastCalledWith({
    kind: "mute-agent",
    agent: "codex",
    muted: false,
  });
  expect(screen.getByRole("button", { name: "Enable Gemini alerts" })).toBeDefined();
});

it("leaves a muted agent out of the live rows, but counts and shows its permission", async () => {
  const [entities, setEntities] = createSignal([agent("needs-input")]);
  render(() => (
    <NotificationBell
      summary={{ ...summary, badge: 0, mutedAgents: ["codex"] }}
      entities={entities()}
      webDecisions={[
        { tabId: 2, leafId: 3, agent: "codex", permission },
        {
          tabId: 4,
          leafId: 5,
          agent: "claude",
          permission: { ...permission, requestId: "request-2" },
        },
      ]}
      onActivate={vi.fn()}
    />
  ));
  const bell = screen.getByRole("button", { name: "Agent notifications" });
  expect(bell.textContent).toBe("2");
  bell.click();
  await screen.findByRole("dialog");
  expect(await screen.findAllByRole("button", { name: "Allow once" })).toHaveLength(2);
  expect(screen.queryByRole("button", { name: "Codex waiting" })).toBeNull();
  setEntities([agent("needs-approval", [permission])]);
  flush();
  expect(screen.getByRole("button", { name: "Codex waiting" })).toBeDefined();
});

// As core/state.ts does it: /app reconciles a whole list, which pairs requests without
// an id by their place, so the second takes the place of the first. The desktop gets
// each changed agent as a new record.
it.each(["/app", "the desktop"])(
  "keeps the second request open to an answer after the first, on %s",
  async (where) => {
    native.agentDecisionRespond.mockResolvedValue(true);
    const second = { ...permission, requestId: "request-2", inputPreview: "two" };
    const state = (requests: PendingPermission[]) => ({
      decisions:
        where === "/app"
          ? requests.map((permission, i) => ({ tabId: i, leafId: i, permission }))
          : [],
      entities:
        where === "/app" ? {} : { "1": agent("needs-approval", requests) },
    });
    const [topic, setTopic] = createStore({ value: state([permission, second]) });
    render(() => (
      <NotificationBell
        summary={summary}
        webDecisions={topic.value.decisions}
        entities={Object.values(topic.value.entities)}
        onActivate={vi.fn()}
      />
    ));
    screen.getByRole("button", { name: "Agent notifications" }).click();
    const buttons = () =>
      screen.getAllByRole<HTMLButtonElement>("button", { name: "Allow once" });
    await screen.findByRole("dialog");
    expect(buttons()).toHaveLength(2);
    buttons()[0]?.click();
    flush();
    expect(buttons().map((button) => button.disabled)).toEqual([true, false]);
    if (where === "/app") setTopic(reconcile({ value: state([second]) }));
    else
      setTopic((draft) => {
        draft.value.entities = state([second]).entities;
      });
    flush();
    expect(screen.getByText("two")).toBeDefined();
    expect(buttons().map((button) => button.disabled)).toEqual([false]);
    buttons()[0]?.click();
    expect(native.agentDecisionRespond).toHaveBeenLastCalledWith("request-2", {
      behavior: "allow",
    });
  },
);
