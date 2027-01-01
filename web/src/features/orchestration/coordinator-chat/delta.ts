import type { ChatAction, ChatReply_Serialize, ChatSnapshot_Serialize } from "@/core/bindings";
import { latest, visible } from "./history";

type Reply = Extract<ChatReply_Serialize, { kind: "snapshot" }>;
type Snapshot = ChatSnapshot_Serialize;

// Reconstruct exactly the host window, independent of older pages loaded
// concurrently. Sequence numbers are immutable within a writer's lifetime.
export function expand(base: Snapshot | undefined, cursor: string | undefined, reply: Reply): Snapshot | undefined {
  const { snapshot, delta } = reply;
  if (!delta) return snapshot;
  if (!base || delta.base !== cursor || base.change.generation !== snapshot.change.generation ||
    base.change.activationEpoch !== snapshot.change.activationEpoch ||
    base.chats?.current !== snapshot.chats?.current ||
    base.chats?.revision !== snapshot.chats?.revision ||
    base.change.revision > snapshot.change.revision
  )
    return;
  const prior = new Map(base.page.records.map((r) => [r.seq, r]));
  const records = [...snapshot.page.records];
  if (delta.prefix) {
    const [from, to] = delta.prefix;
    const source = prior.get(from);
    const index = records.findIndex(r => r.seq === to);
    const target = records[index];
    if (source?.item.kind !== "assistant" || target?.item.kind !== "assistant" || source.turn !== target.turn) return;
    records[index] = { ...target, item: { ...target.item, text: source.item.text + target.item.text } };
  }
  for (const seq of delta.keep) {
    const row = prior.get(seq);
    if (!row) return;
    records.push(row);
  }
  records.sort((a, b) => a.seq - b.seq);
  if (records.some((r, i) => r.seq > snapshot.change.revision || r.seq === records[i - 1]?.seq)) return;
  return { ...snapshot, page: { ...snapshot.page, records } };
}

export async function fetchWindow(
  request: (action: ChatAction) => Promise<ChatReply_Serialize>,
  base?: Snapshot,
  cursor?: string,
) {
  if (base && cursor) {
    const reply = await request({ kind: "updates", cursor });
    if (reply.kind === "snapshot") {
      const snapshot = expand(base, cursor, reply);
      if (snapshot) return { ...reply, snapshot };
    }
  }
  const reply = await request({ kind: "snapshot" });
  if (reply.kind !== "snapshot" || reply.delta) throw Error();
  return reply;
}

export function mergeWindow(old: Snapshot["page"], next: Snapshot["page"]) {
  const merged = latest(old, next);
  return merged === next ? next : { ...merged, records: visible(merged.records) };
}
