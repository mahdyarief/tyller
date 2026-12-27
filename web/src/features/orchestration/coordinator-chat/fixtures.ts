import type {
  ChatRecord_Serialize,
  ChatSnapshot_Serialize,
} from "@/core/bindings";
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
