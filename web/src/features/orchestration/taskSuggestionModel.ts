import { defaultStorage } from "@/core/defaultStorage";
import { createSignal, onCleanup } from "solid-js";
import type { Attention } from "./board/boardRequests";
import type { TaskItem } from "./workerSessionModel";

/** A task the viewer may already see, with what its host knows about it. */
export type SuggestionSource = {
  space: string;
  task: Pick<TaskItem, "id" | "title" | "status" | "revision" | "decision" | "snoozedUntil" | "createdAt" | "updatedAt" | "parentTask" | "byWorker">;
  attention?: Attention;
  /** A worker is on it now, or may be. */
  active: boolean;
  /** The question, request or run behind it. These change without a new task revision. */
  evidence?: string;
};

export type Suggestion = {
  /** Changes with the Space, task, reason and revision, so a dismissal ends by itself. */
  key: string;
  space: string;
  task: SuggestionSource["task"];
  why: string;
};

/** Why the task is worth a look, the same in Tasks and on the board. */
export function attentionOf(
  task: Pick<TaskItem, "reason" | "status">,
  reviewable: boolean,
): Attention | undefined {
  if (task.reason) return task.reason;
  if (task.status === "needs_you") return "asked";
  return reviewable ? "review" : undefined;
}

const DAY = 86_400_000;
export const NEGLECTED_DAYS = 7;

const DECISIONS: Partial<Record<Attention, string>> = {
  question: "Asks a question you have not answered",
  approval: "Waits for your approval",
  stop: "Waits for your decision to stop a worker",
  asked: "Waits for your answer",
};
/** Nothing is suggested for a state this version does not know. */
const OTHERS: Attention[] = ["brief", "review", "failed", "stopped", "quiet"];
const OPEN = ["in_progress", "waiting", "needs_you"];

function reasonOf({ task, attention, active }: SuggestionSource, now: number) {
  const { status } = task;
  if (task.snoozedUntil || (status !== "planned" && !OPEN.includes(status))) return;
  const decision = attention && DECISIONS[attention];
  if (attention && !decision && !OTHERS.includes(attention)) return;
  if (decision && !task.decision?.answer) return { rank: 0, reason: attention, why: decision };
  if (attention === "review") return { rank: 1, reason: "review", why: "Its result is not reviewed yet" };
  if (active) return;
  if (status === "planned") return { rank: 3, reason: "backlog", why: "In the backlog, not started" };
  const changed = task.updatedAt ?? task.createdAt;
  const days = changed === undefined ? 0 : Math.floor((now - changed) / DAY);
  if (days >= NEGLECTED_DAYS) return { rank: 2, reason: "neglected", why: `No change for ${days} days` };
}

/** The worker that split its task checks this result itself while it works. */
const checkedByWorker = ({ space, task, attention }: SuggestionSource, all: readonly SuggestionSource[]) =>
  attention === "review" && !!task.byWorker &&
  all.some((other) => other.active && other.space === space && other.task.id === task.parentTask);

/** Every task worth a look, best first and in the same order on every read. */
export function rankSuggestions(sources: readonly SuggestionSource[], now: number) {
  return sources
    .flatMap((source) => {
      const found = reasonOf(source, now);
      if (!found || checkedByWorker(source, sources)) return [];
      const { space, task, evidence } = source;
      return {
        rank: found.rank,
        at: task.updatedAt ?? task.createdAt ?? Number.MAX_SAFE_INTEGER,
        key: JSON.stringify([space, task.id, found.reason, task.revision, evidence]),
        space,
        task,
        why: found.why,
      };
    })
    .sort((a, b) =>
      a.rank - b.rank || a.at - b.at || a.space.localeCompare(b.space) || a.task.id - b.task.id);
}

/** At most three, of which at most one from the backlog. */
export function pickSuggestions(
  ranked: ReturnType<typeof rankSuggestions>,
  dismissed: readonly string[],
): Suggestion[] {
  const left = ranked.filter((item) => !dismissed.includes(item.key));
  const backlog = left.find((item) => item.rank === 3);
  return left.filter((item) => item.rank < 3 || item === backlog).slice(0, 3);
}

const STORE = "tyller.tasks.dismissed";
type Dismissed = Record<string, string[]>;

/** Dismissed keys by Space. They hold numbers and ids, never a title. */
function readDismissed(): Dismissed {
  try {
    const value = JSON.parse(defaultStorage()?.getItem(STORE) ?? "{}");
    return value && typeof value === "object" ? value : {};
  } catch {
    return {};
  }
}

/** The strips on screen: the board can lie over Tasks. */
const strips = new Set<(dismissed: Dismissed) => void>();

/** What the person dismissed, shared by every strip. */
export function createDismissals() {
  const [dismissed, setDismissed] = createSignal(readDismissed());
  const update = (next: Dismissed) => void setDismissed(next);
  strips.add(update);
  onCleanup(() => strips.delete(update));
  function dismiss({ space, key }: Suggestion, ranked: readonly Suggestion[]) {
    const saved = readDismissed();
    const current = new Set(ranked.map((item) => item.key));
    // Keys of an earlier revision can never match again.
    const old = [...(saved[space] ?? []), ...(dismissed()[space] ?? [])].filter((item) =>
      current.has(item));
    const next = { ...dismissed(), ...saved, [space]: [...new Set([...old, key])] };
    for (const show of strips) show(next);
    try {
      defaultStorage()?.setItem(STORE, JSON.stringify(next));
    } catch {
      // It stays dismissed until the strips close.
    }
  }
  return { dismissed: () => Object.values(dismissed()).flat(), dismiss };
}
