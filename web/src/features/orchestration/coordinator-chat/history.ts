import type {
  ChatItem_Serialize,
  ChatPage_Serialize,
  ChatRecord_Serialize,
  ChatSnapshot_Serialize,
  ReplyShape_Serialize,
} from "@/core/bindings";
import type { TaskItem } from "../workerSessionModel";
import { displayAnswer } from "./groupAnswer";

export const turnStatus = {
  accepted: "Waiting",
  queued: "Queued",
  running: "Working",
  awaitingApproval: "Awaiting approval",
  completed: "",
  failed: "Failed",
  cancelled: "Cancelled",
  uncertain: "Interrupted · check history",
};

// A paged journal can omit the latest turn. Text replaces progress, never a failure.
export function fallbackStatus(snapshot: ChatSnapshot_Serialize, page: ChatPage_Serialize) {
  const { state, activeTurn } = snapshot;
  if (!state || state === "completed") return;
  const progress = state === "running" || state === "queued" || state === "accepted";
  if (page.records.some(({ turn, item }) =>
    (!activeTurn || turn === activeTurn) &&
    (item.kind === "turn" || (progress && item.kind === "assistant" && item.text)),
  )) return;
  return turnStatus[state];
}

export function memoryLabel(item: Extract<ChatItem_Serialize, { kind: "memoryUpdated" }>) {
  if (item.author === "outside") return ["Memory changed outside this chat."];
  if (item.change === "undone") return ["Memory change undone"];
  if (item.change === "forgotten" && item.document === "index")
    return ["Memory forgotten"];
  return [`Memory ${item.change ?? "updated"}`, item.fact];
}

export function describe(item: ChatItem_Serialize, label: string) {
  switch (item.kind) {
    case "user":
      return ["You", item.text, ...(item.images?.length ? [`${item.images.length} attached images`] : [])];
    case "assistant":
      return [
        `${label}${item.partial ? " · responding" : ""}${item.truncated ? " · truncated" : ""}`,
        item.text,
      ];
    case "turn":
      return [
        item.state === "uncertain"
          ? "Interrupted · check history"
          : item.state === "awaitingApproval"
            ? "Awaiting approval"
            : `Turn · ${item.state}`,
        item.reason,
      ];
    case "mindMap":
      return ["Mind map", item.title];
    case "tool":
      return [
        `${item.name} · ${item.allowed ? "allowed" : "denied"}`,
        item.summary,
      ];
    case "worker":
      return [
        item.run ? `Worker · ${item.run}` : `Task #${item.task}`,
        item.summary,
      ];
    case "closed":
      return [`Closed · Task #${item.task} ${item.title}`, [item.result, ...item.links, item.followUp && `Next: task #${item.followUp.task}`].filter(Boolean).join(" · ")];
    case "memoryUpdated":
      return memoryLabel(item);
    case "newConversation":
      return ["New conversation", ""];
    case "engineChanged":
      return ["Engine changed", label];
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

/** The task of a turn. The host writes `auto` for one it made, or why it could not. */
type Tracked = { task?: number; auto?: boolean; untracked?: string };

function receipt({ source, item }: RecordItem): Tracked | undefined {
  if (item.kind !== "effectEnded" || !item.receipt) return;
  try {
    const value = JSON.parse(item.receipt);
    const tracking = source === "bot" && item.operation === "track_turn";
    if (!item.success) {
      if (tracking && typeof value?.untracked === "string")
        return { untracked: value.untracked };
      return;
    }
    const task = value?.task;
    if (!Number.isInteger(task) || task <= 0 || task > 0xffff_ffff) return;
    if (tracking && value.auto === true) return { task, auto: true };
    return { task };
  } catch { /* Older tools may have plain text receipts. */ }
}

const PERMISSION = "[[worker-permission]]";

/** Splits off a last line that is the permission marker, or the start of one while it is written. */
function permission(text: string, unfinished: boolean) {
  const start = text.trimEnd().lastIndexOf("\n") + 1;
  const line = text.slice(start).trim();
  const asked = line === PERMISSION;
  const cut = asked || (unfinished && line.startsWith("[[") && PERMISSION.startsWith(line));
  return { asked, text: cut ? text.slice(0, start).trimEnd() : text };
}

/** Whether the engine finished a message of the person and wrote nothing for it. */
function empty(row: HistoryEntry) {
  if (row.answer || row.asks || row.record.source === "automatic") return false;
  return !!row.shape || (row.state === "completed" && row.user !== undefined && row.events.some(({ item }) =>
    item.kind === "effectEnded" && item.success && item.operation === `${row.record.engine}_turn`));
}

type RecordItem = ChatRecord_Serialize;
type Worker = Extract<ChatItem_Serialize, { kind: "worker" }>;
type Turn = Extract<ChatItem_Serialize, { kind: "turn" }>;

export type HistoryEntry = {
  ask?: { task: number; revision: number; question: string; answer?: string };
  seq: number;
  record: RecordItem;
  lastSeq?: number;
  events: RecordItem[];
  user?: string;
  groupAnswer?: () => string | undefined;
  /** The task this message is a comment on. */
  about?: number;
  images?: string[];
  mindMap?: Extract<ChatItem_Serialize, { kind: "mindMap" }>;
  answer?: string[];
  /** Everything the agent wrote. Set only with a valid `shape`. */
  written?: string;
  shape?: ReplyShape_Serialize;
  /** A question card of this turn carries its answer. */
  asks?: boolean;
  /** The person still waits for an answer that this turn did not give. */
  unanswered?: boolean;
  needsWorkers?: boolean;
  partial?: boolean;
  truncated?: boolean;
  state?: Turn["state"];
  context?: Turn["context"];
  reason?: string | null;
  started?: number;
  answeredAt?: number;
  previousFailure?: boolean;
  continued?: boolean;
  tracked?: Tracked;
  worker?: Worker;
  title?: string;
  status?: string;
  report?: string;
  /** What the person last wrote on the task card. */
  asked?: string;
  exited?: boolean;
};

// The host starts a message of the person with this line. No worker name holds a break.
const OWNER = "Owner message\n";

// Host task changes use "title · status", reports use "name · state · message".
// Keep separators in the report itself and never derive navigation from prose.
function updateTask(row: HistoryEntry, item: Worker) {
  if (!item.run) {
    const split = item.summary.lastIndexOf(" · ");
    if (split > 0) {
      row.title = item.summary.slice(0, split);
      const status = item.summary.slice(split + 3);
      if (!row.report || !["waiting", "in_progress"].includes(status))
        row.status = status;
    }
    return;
  }
  if (item.run !== row.worker?.run) {
    row.status = undefined;
    row.report = undefined;
    row.asked = undefined;
    row.exited = false;
  }
  row.worker = item;
  if (item.summary.startsWith(OWNER)) {
    row.asked = item.summary.slice(OWNER.length);
    return;
  }
  const report = /^(.+?) · (progress|question|failed|done) · ([\s\S]*)$/.exec(
    item.summary,
  );
  if (report) {
    row.status = report[2];
    row.report = report[3];
  } else if (item.summary.endsWith(" · exited")) {
    row.exited = true;
    if (row.status !== "done" && row.status !== "failed") row.status = "ended";
  } else {
    row.report = item.summary;
  }
}

/** Offsets must fit the text they came with. Otherwise the whole text is shown. */
function fits({ version, total, steps, answer }: ReplyShape_Serialize, text: string) {
  if (version !== 1 || !Array.isArray(steps) || !(total >= steps.length)) return false;
  const marks = steps.map(({ at }) => at);
  const ordered = (list: number[]) =>
    list.every((at, i) => Number.isInteger(at) && at >= (list[i - 1] ?? 0) && at <= text.length);
  return ordered(marks) && (!answer || ordered([answer.start, answer.end]));
}

// Keep the same DOM key across cumulative text batches and worker retries.
export function rows(
  records: RecordItem[],
  tasks?: () => TaskItem[] | undefined,
) {
  const groups = new Map<string, HistoryEntry>();
  const result: HistoryEntry[] = [];
  const taskByRun = new Map<string, string>();
  for (const { item } of records) {
    if (item.kind === "worker" && item.run && item.task)
      taskByRun.set(item.run, item.task);
  }
  const asks = new Map<string, HistoryEntry>();
  const asking = new Set<string>();
  const tracked = new Map<string, Tracked>();
  let lastTurn: HistoryEntry | undefined;
  let interrupted: HistoryEntry | undefined;
  for (const record of visible(records)) {
    const { seq, item, turn } = record;
    const bound = receipt(record);
    if (turn && bound) tracked.set(turn, bound);
    if (record.source === "tool" && item.kind === "effectEnded" && ["task_update", "ask_owner"].includes(item.operation) && item.success && item.receipt) {
      try {
        const ask = JSON.parse(item.receipt);
        if (typeof ask?.question === "string" && Number.isInteger(ask.task) && Number.isInteger(ask.revision)) {
          const question = { seq, record, events: [], ask };
          asks.set(`answer/${ask.task}/${ask.revision}`, question);
          result.push(question);
          if (turn) asking.add(turn);
          continue;
        }
      } catch { /* Older tools may have plain text receipts. */ }
    }
    const worker =
      item.kind === "worker" && (item.task || item.run) ? item : undefined;
    const task = worker && (worker.task || taskByRun.get(worker.run));
    const key = worker
      ? task
        ? `task:${task}`
        : `run:${worker.run}`
      : turn
        ? `turn:${turn}`
        : `event:${seq}`;
    let row = groups.get(key);
    if (!row) {
      row = { seq, record, events: [] };
      groups.set(key, row);
      result.push(row);
      if (turn && !worker) lastTurn = row;
    }
    row.lastSeq = seq;
    if (worker) {
      const resolved = { ...worker, task: task ?? null };
      row.worker ??= resolved;
      updateTask(row, resolved);
    } else if (item.kind === "user") {
      const { request, source } = record;
      const question = asks.get(request ?? "");
      const ask = question?.ask;
      // Only the host can issue answer/ requests. Re-check this chat's tasks
      // when displayed, including after a handoff or a change of access.
      if (
        turn &&
        request?.startsWith("answer/") &&
        (source === "desktop" || source === "browser")
      ) {
        const target = question ?? row;
        target.groupAnswer = () => {
          const task = tasks?.()?.find(
            (t) => request === `answer/${t.id}/${t.decision?.revision}`,
          );
          if (
            task &&
            (ask
              ? task.decision?.question === ask.question
              : target.user === item.text)
          )
            return displayAnswer(task, item.text, true);
        };
      }
      if (ask) ask.answer = item.text.split("\n").slice(2).join(" ").replace(/^.*?: /, "");
      else {
        const about = /^comment\/(\d+)\//.exec(request ?? "");
        if (about) row.about = Number(about[1]);
        row.user = (row.user ?? "") + (about ? item.text.replace(/^Task #.*\nComment: /, "") : item.text);
      }
      if (item.images?.length) row.images = item.images;
    } else if (item.kind === "mindMap") {
      row.mindMap = item;
    } else if (item.kind === "assistant") {
      if (item.text) {
        row.answeredAt ??= record.timestampMs;
        row.answer ??= [];
        row.answer.push(item.text);
      }
      const whole = (row.answer?.length ?? 0) < 2;
      row.shape = item.shape && whole && fits(item.shape, item.text) ? item.shape : undefined;
      row.partial = item.partial;
      row.truncated ||= item.truncated;
      if (item.partial && !row.state) row.state = "running";
    } else if (item.kind === "turn") {
      if (item.state !== "queued" && item.state !== "cancelled") interrupted = row;
      if (item.reason === "continuing") {
        row.continued = true;
        row.answer?.push("\n\n");
        row.started = record.timestampMs;
      }
      row.context = item.context;
      row.state = item.state;
      row.reason = item.reason;
      if (item.state === "running") row.started ??= record.timestampMs;
    }
    if (item.kind !== "user" && item.kind !== "assistant")
      row.events.push(record);
  }
  for (const row of result) {
    row.tracked = tracked.get(row.record.turn ?? "");
    if (row.state === "failed" || row.state === "uncertain" || row.state === "cancelled")
      row.previousFailure = row !== (row.state === "uncertain" ? interrupted : lastTurn);
    if (row.answer) {
      const written = row.answer.join("");
      const { asked, text } = permission(written, !!row.partial);
      if (asked) row.needsWorkers = row.record.source !== "automatic" &&
        (row.state === "completed" || !row.state);
      if (text !== written) row.answer = [text];
    }
    if (row.shape) {
      const { answer } = row.shape;
      row.written = row.answer?.join("") ?? "";
      const final = answer ? row.written.slice(answer.start, answer.end) : "";
      row.answer = final ? [final] : undefined;
    } else if (!row.answer?.join("").trim()) row.answer = undefined;
    row.asks = asking.has(row.record.turn ?? "");
    row.unanswered = empty(row);
  }
  return result;
}
