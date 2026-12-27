import type {
  ChatItem_Serialize,
  ChatPage_Serialize,
  ChatRecord_Serialize,
} from "@/core/bindings";

export const turnStatus = {
  accepted: "Waiting", queued: "Waiting", running: "Working",
  awaitingApproval: "Awaiting approval", completed: "Done",
  failed: "Failed", cancelled: "Cancelled", uncertain: "Interrupted · outcome unknown",
};

export function describe(item: ChatItem_Serialize) {
  switch (item.kind) {
    case "user":
      return ["You", item.text];
    case "assistant":
      return [
        `Codex${item.partial ? " · responding" : ""}${item.truncated ? " · truncated" : ""}`,
        item.text,
      ];
    case "turn":
      return [
        item.state === "uncertain"
          ? "Interrupted · outcome unknown"
          : item.state === "awaitingApproval"
            ? "Awaiting approval"
            : `Turn · ${item.state}`,
        item.reason,
      ];
    case "tool":
      return [
        `${item.name} · ${item.allowed ? "allowed" : "denied"}`,
        item.summary,
      ];
    case "worker":
      return [item.run ? `Worker · ${item.run}` : `Task #${item.task}`, item.summary];
    case "engineChanged":
      return ["Engine changed", "Codex"];
    case "effectStarted":
      return ["Started", item.operation];
    case "effectEnded":
      return [item.success ? "Succeeded" : "Failed", item.operation];
  }
}

// Only carry older pages across overlapping windows. A gap must be paged anew.
// Replace the whole live tail, including provisional text that disappeared.
export function latest(previous: ChatPage_Serialize, page: ChatPage_Serialize) {
  const first = page.records[0]?.seq;
  if (
    page.nextBefore === null ||
    first === undefined ||
    !previous.records.some((r) => r.seq === first)
  )
    return page;
  return {
    nextBefore: previous.nextBefore,
    records: [
      ...previous.records.filter((r) => r.seq < first),
      ...page.records,
    ],
  };
}

export function prepend(
  previous: ChatPage_Serialize,
  page: ChatPage_Serialize,
  before: number,
) {
  if (previous.nextBefore !== before) return previous;
  const older: ChatRecord_Serialize[] = page.records.filter(
    (r) => r.seq < before,
  );
  return {
    records: [...older, ...previous.records],
    nextBefore: page.nextBefore,
  };
}

// A cumulative answer may span pages. Keep every fragment of its newest batch.
export function visible(records: ChatRecord_Serialize[]) {
  const batches = new Map<string, number>();
  for (const { turn, item } of records) {
    if (turn && item.kind === "assistant" && item.batch != null)
      batches.set(turn, item.batch);
  }
  return records.filter(
    ({ turn, item }) =>
      !turn ||
      item.kind !== "assistant" ||
      item.batch == null ||
      batches.get(turn) === item.batch,
  );
}

// Keep the first row stable as the turn advances, including across page boundaries.
export function rows(records: ChatRecord_Serialize[]) {
  type Row = { seq: number; record: ChatRecord_Serialize; events?: ChatRecord_Serialize[] };
  const groups = new Map<string, Row>();
  const result: Row[] = [];
  for (const record of visible(records)) {
    const { seq, item, turn } = record;
    if (!turn || !(item.kind === "turn" || item.kind === "effectStarted" || item.kind === "effectEnded")) {
      result.push({ seq, record });
      continue;
    }
    let row = groups.get(turn);
    if (!row) {
      row = { seq, record, events: [] };
      groups.set(turn, row);
      result.push(row);
    }
    row.events?.push(record);
    if (item.kind === "turn" || row.record.item.kind !== "turn") row.record = record;
  }
  return result;
}
