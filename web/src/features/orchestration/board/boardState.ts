import { statusLabel } from "../TaskStatus";
import { attentionOf, rankSuggestions } from "../taskSuggestionModel";
import { ATTENTION_LABEL, countNeeds } from "../waitingLabel";
import type {
  Attention,
  BoardCoordinator,
  BoardReply,
  BoardSpace,
  BoardTask,
} from "./boardRequests";

export const COLUMNS = [
  { id: "backlog", label: "Backlog", empty: "Nothing planned." },
  { id: "working", label: "Working", empty: "Nobody is working." },
  { id: "needs_you", label: "Needs you", empty: "Nothing needs you." },
  { id: "done", label: "Done", empty: "Nothing finished yet." },
] as const;

export type ColumnId = (typeof COLUMNS)[number]["id"];

/** What one Space contributes. `reply` stays while a later read fails. */
export type SpaceBoard = {
  space: BoardSpace;
  reply?: BoardReply;
  problem?: "denied" | "failed";
  /** When the shown reply came. */
  readAt?: number;
  /** Reads the Space again, joined with a change that arrives meanwhile. */
  refresh: () => void;
  /** Shows a reply, unless a newer one is there. */
  adopt: (reply: BoardReply) => void;
};

export type BoardCard = {
  key: string;
  space: BoardSpace;
  task: BoardTask;
  /** The task this one is a part of, while it exists. */
  parent?: string;
  /** Drawn under that task. */
  nested?: boolean;
  /** Its own parts, without the canceled ones. */
  parts?: { done: number; total: number };
};

/** What the board shows again when the person comes back to it. */
export type BoardView = {
  /** Current, unobscured Needs you cards. Cleared on close, never persisted. */
  onVisible?: (cards: readonly BoardCard[]) => void;
  filter?: string;
  column?: ColumnId;
  /** Left by opening a card. */
  returning?: boolean;
  lists?: Partial<Record<ColumnId, ListView>>;
};
export type ListView = { limit: number; top: number };

/** These say what became of the worker. The person has nothing to do. */
const TOLD: readonly Attention[] = [
  "review",
  "exited",
  "stopped",
  "quiet",
];

export function columnOf(task: BoardTask): ColumnId {
  if (task.status === "done" || task.status === "canceled") return "done";
  if (task.attention && !TOLD.includes(task.attention)) return "needs_you";
  if (!task.attention && task.status === "needs_you") return "needs_you";
  return task.status === "planned" ? "backlog" : "working";
}

const AMBER = "bg-amber-500/20 text-amber-900 dark:text-amber-200";
const PLAIN = "bg-foreground/10 text-koma-fg";

/** The colours of each reason; only Failed is a solid colour. */
const TONE: Partial<Record<Attention, string>> = {
  question: "bg-sky-500/20 text-sky-900 dark:text-sky-200",
  review: "bg-violet-500/20 text-violet-900 dark:text-violet-200",
  failed: "bg-red-700 font-semibold text-white",
  exited: "bg-orange-500/20 text-orange-900 dark:text-orange-200",
  stopped: PLAIN,
  quiet: "border-dashed border-foreground/50 text-koma-fg",
};

const activeRuns = (task: BoardTask) =>
  task.activeRuns ?? Number(!!task.run?.active);

/** Says Running only while a worker runs. */
export function cardLabel(
  task: BoardTask,
): readonly [label: string, tone: string] {
  if (task.attention && columnOf(task) !== "done")
    return [
      ATTENTION_LABEL[task.attention] ?? ATTENTION_LABEL.asked,
      TONE[task.attention] ?? AMBER,
    ];
  if (task.status === "in_progress" && activeRuns(task))
    return ["Running", "bg-sidebar-ring/20 text-koma-fg"];
  return [
    statusLabel(task.status),
    task.status === "waiting"
      ? "border-dashed border-koma-border text-koma-dim"
      : PLAIN,
  ];
}

/** `4:07`, and `2 h 05 min` from one hour on. */
export function formatElapsed(since: number, now: number) {
  const seconds = Math.max(0, Math.floor((now - since) / 1000));
  const two = (value: number) => String(value).padStart(2, "0");
  const minutes = Math.floor(seconds / 60);
  return minutes < 60
    ? `${minutes}:${two(seconds % 60)}`
    : `${Math.floor(minutes / 60)} h ${two(minutes % 60)} min`;
}

export function coordinatorText(
  { state, since, queued, terminal }: BoardCoordinator,
  now: number,
) {
  if (state === "idle" && terminal) return `in terminal ${terminal.name}`;
  if (state === "queued") return `${queued ?? 1} queued`;
  if (state === "waiting") return "waiting for you";
  if (state !== "working") return state;
  return `working${since ? ` ${formatElapsed(since, now)}` : ""}${queued ? `, ${queued} queued` : ""}`;
}

/** `4 need you`, with failures named apart. */
export const needsYouLabel = ({ needsYou, failed }: Omit<SpaceCount, "running">) => {
  const you = `${needsYou} ${needsYou === 1 ? "needs" : "need"} you`;
  if (!failed) return you;
  return needsYou ? `${you} · ${failed} failed` : `${failed} failed`;
};

export type SpaceCount = { running: number; needsYou: number; failed: number };

/** A worker that asks still runs, so a task can count twice. */
export const countTasks = (boards: readonly Shown[]): SpaceCount => {
  let running = 0;
  const needs: BoardTask[] = [];
  for (const { reply } of boards) {
    for (const task of reply?.tasks ?? []) {
      running += activeRuns(task);
      if (columnOf(task) === "needs_you") needs.push(task);
    }
  }
  return { running, ...countNeeds(needs) };
};

export type Shown = Pick<SpaceBoard, "space" | "reply" | "problem" | "readAt">;

/**
 * What the board covers. It names no Space that this device may not see: a
 * paired device gets only the number of those that are off.
 */
export function scopeText(
  boards: readonly Shown[],
  off: readonly string[],
  paired: boolean,
) {
  const count = (test: (board: Shown) => boolean) => boards.filter(test).length;
  const covered = count(({ reply }) => !!reply?.enabled);
  const loading = count(({ reply, problem }) => !reply && !problem);
  const unread = count(({ reply, problem }) => !reply && problem === "failed");
  const denied = count(({ problem }) => problem === "denied");
  return [
    (covered !== 1 || boards.length !== 1) &&
      `Covers ${covered} of ${boards.length} ${boards.length === 1 ? "Space" : "Spaces"}`,
    loading && `${loading} still loading`,
    unread && `${unread} not read`,
    denied && `${denied} not visible to this device`,
    off.length && (paired ? `${off.length} off` : `Off: ${off.join(", ")}`),
  ]
    .filter(Boolean)
    .join(" · ");
}

const changed = ({ task }: BoardCard) => task.updatedAt ?? task.createdAt ?? 0;

/** Same place for equal cards on every read: by Space, then by task. */
const byPlace = (a: BoardCard, b: BoardCard) =>
  a.space.name.localeCompare(b.space.name) ||
  a.space.spaceId.localeCompare(b.space.spaceId) ||
  a.task.id - b.task.id;

/** Puts each part right after its task, when both are in this column. */
function nest(cards: BoardCard[]) {
  const id = (card: BoardCard, task?: number) => `${card.space.key}:${task}`;
  const here = new Set(cards.map((card) => card.key));
  const parts = new Map<string, BoardCard[]>();
  const tops: BoardCard[] = [];
  for (const card of cards) {
    const parent = id(card, card.task.parentTask);
    if (card.parent === undefined || !here.has(parent)) tops.push(card);
    else parts.set(parent, [...(parts.get(parent) ?? []), card]);
  }
  const placed = new Set<BoardCard>();
  const place = (card: BoardCard, nested: boolean) => {
    if (placed.has(card)) return;
    placed.add(card);
    card.nested = nested;
    for (const part of parts.get(card.key) ?? []) place(part, true);
  };
  for (const card of tops) place(card, false);
  // Tasks that name each other as parent have no top.
  for (const card of cards) place(card, false);
  return [...placed];
}

/** Every task once. Task numbers belong to a Space, so the key holds both. */
export function projectBoard(boards: readonly Shown[]) {
  const columns: Record<ColumnId, BoardCard[]> = {
    backlog: [],
    working: [],
    needs_you: [],
    done: [],
  };
  for (const { space, reply } of boards) {
    const tasks = reply?.tasks ?? [];
    const titles = new Map(tasks.map((task) => [task.id, task.title]));
    const parts = new Map<number, { done: number; total: number }>();
    for (const { parentTask, status } of tasks) {
      if (parentTask === undefined || status === "canceled") continue;
      const { done, total } = parts.get(parentTask) ?? { done: 0, total: 0 };
      parts.set(parentTask, {
        done: done + (status === "done" ? 1 : 0),
        total: total + 1,
      });
    }
    for (const task of tasks)
      columns[columnOf(task)].push({
        key: `${space.key}:${task.id}`,
        space,
        task,
        parent:
          task.parentTask === undefined
            ? undefined
            : titles.get(task.parentTask),
        parts: parts.get(task.id),
      });
  }
  columns.backlog.sort(byPlace);
  columns.working.sort(byPlace);
  columns.needs_you.sort((a, b) => changed(a) - changed(b) || byPlace(a, b));
  columns.done.sort((a, b) => changed(b) - changed(a) || byPlace(a, b));
  for (const { id } of COLUMNS) columns[id] = nest(columns[id]);
  return columns;
}

/** What to look at next in these Spaces, by the rules of the Tasks page. */
export const suggestTasks = (boards: readonly Shown[], now: number) =>
  rankSuggestions(
    boards.flatMap(({ space, reply }) =>
      (reply?.tasks ?? []).map((task) => {
        const attention = task.attention ?? attentionOf(task, false);
        return {
          space: space.spaceId,
          task,
          attention,
          active: !!activeRuns(task),
          evidence: attention === "review" ? task.runs?.at(-1) : task.evidence,
        };
      }),
    ),
    now,
  );

export const PAGE = 50;
