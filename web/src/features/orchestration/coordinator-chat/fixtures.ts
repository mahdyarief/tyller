import type {
  ChatRecord_Serialize,
  ChatSnapshot_Serialize,
} from "@/core/bindings";
import { coordinatorReply } from "../tests/fixtures/coordinator";
export function record(
  seq: number,
  text: string,
  partial = false,
): ChatRecord_Serialize {
  return {
    seq,
    version: 1,
    revision: seq,
    turn: "t",
    timestampMs: 1,
    source: "bot",
    engine: "codex",
    request: null,
    model: null,
    item: { kind: "assistant", batch: null, text, partial, truncated: false },
  };
}
export function reply(options: Partial<ChatSnapshot_Serialize> = {}) {
  return {
    kind: "snapshot" as const,
    access: coordinatorReply({
      active: { agentId: options.engine ?? "codex", modelId: null },
      delegation: "notPermitted",
      ready: options.available ?? true,
      agents: coordinatorReply().access.agents.map(a => ({
        ...a, available: a.id === (options.engine ?? "codex") && options.available !== false,
      })),
    }).access,
    snapshot: {
      change: { activationEpoch: 4, revision: 1, generation: 2 },
      engine: "codex" as const,
      available: true,
      canAssign: true,
      canStop: true,
      readOnly: false,
      storageWarning: false,
      activeTurn: null,
      state: null,
      page: { records: [record(1, "Hello")], nextBefore: null },
      ...options,
    },
  };
}

export const memoryFixture = {
  kind: "memory",
  document: "index",
  revision: "rev1",
  text: "- 2026-01-01 Prefer concise answers",
  topics: ["build"],
  legacy: false,
  author: "bot",
} satisfies import("@/core/bindings").ChatReply_Serialize;

export const memoryUpdateFixture = {
  ...record(2, ""),
  item: {
    kind: "memoryUpdated",
    document: "index",
    fact: "Prefer concise answers",
    first: true,
    author: "bot",
    change: "added",
    undo: "undo1",
  },
} satisfies ChatRecord_Serialize;
