import type {
  ChatAccess_Serialize,
  ChatReply_Serialize,
} from "@/core/bindings";

const fresh = {
  ready: true,
  reason: null,
  action: null,
  rights: {
    view: true,
    send: true,
    manage: true,
    approve: true,
    stop: true,
    delegate: false,
    terminalMcp: false,
  },
  delegation: "allowWorkers",
  active: { agentId: "codex", modelId: null },
  pending: null,
  agents: [
    {
      id: "codex",
      label: "Codex",
      available: true,
      reason: null,
      models: [],
    },
    {
      id: "claude",
      label: "Claude Code",
      available: false,
      reason: "launcherUnavailable",
      models: [],
    },
  ],
} satisfies ChatAccess_Serialize;

export function coordinatorReply(overrides: Partial<ChatAccess_Serialize> = {}) {
  const access = { ...fresh, ...overrides };
  return {
    kind: "snapshot",
    access,
    snapshot: {
      change: { activationEpoch: 0, revision: 0, generation: 1 },
      engine: access.active.agentId,
      available: access.agents.some(
        (agent) => agent.id === access.active.agentId && agent.available,
      ),
      canAssign: access.rights.send,
      canStop: access.rights.stop,
      readOnly: access.reason === "readOnly",
      storageWarning: false,
      activeTurn: null,
      state: null,
      page: { records: [], nextBefore: null },
    },
  } satisfies ChatReply_Serialize;
}

export const viewOnlyReply = coordinatorReply({
  ready: false,
  reason: "viewOnly",
  action: "askOwner",
  delegation: "notPermitted",
  rights: {
    ...fresh.rights,
    send: false,
    manage: false,
    approve: false,
    stop: false,
  },
});

export const pendingReply = coordinatorReply({
  agents: [
    fresh.agents[0],
    {
      ...fresh.agents[1],
      available: true,
      reason: null,
      models: [{ id: "sonnet", label: "Sonnet" }],
    },
  ],
  pending: { agentId: "claude", modelId: "sonnet" },
});
