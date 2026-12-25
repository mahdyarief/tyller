import type {
  DiffHunk_Serialize,
  DiffLine_Serialize,
  FileStatus,
  GaveUp,
  PageProblem,
  TurnView_Serialize,
  UndoRefusal,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { displayAgent } from "@/features/agents/lib/format";
import { stateText } from "@/features/agents/monitor/activity";

export type ReviewAgent = {
  tabId: number;
  pane: number;
  title?: string;
  status?: string;
  provider?: string;
};

export type LineRow = {
  key: string;
  kind: "line";
  line: DiffLine_Serialize;
};
export type DiffRow =
  | { key: string; kind: "hunk"; hunk: DiffHunk_Serialize }
  | LineRow;

export function diffRows(hunks: readonly DiffHunk_Serialize[]): DiffRow[] {
  return hunks.flatMap((hunk, index) => [
    { key: `hunk:${index}`, kind: "hunk" as const, hunk },
    ...hunk.lines.map((line) => ({
      key: `${line.kind === "remove" ? "old" : "new"}:${lineNumber(line)}`,
      kind: "line" as const,
      line,
    })),
  ]);
}

export function lineNumber(line: DiffLine_Serialize) {
  return line.kind === "remove" ? line.oldLine : line.newLine;
}

const MAX_SHOWN = 2_000;
/** One line of a packed file can be megabytes long. */
export function shownText(text: string): string {
  const line = text.replace(/\r$/, "");
  return line.length > MAX_SHOWN ? `${line.slice(0, MAX_SHOWN)}…` : line;
}

export type Draft = { path: string; key: string; line: DiffLine_Serialize };

/** What the agent reads: where, the line itself, and the comment. */
export function commentText({ path, line }: Draft, comment: string): string {
  const removed = line.kind === "remove" ? " (removed line)" : "";
  const code = line.text.trim();
  const quote = code.length > 200 ? `${code.slice(0, 200)}…` : code;
  return `${path}:${lineNumber(line)}${removed}\n${quote ? `> ${quote}\n` : ""}${comment.trim()}`;
}

/** The agent of this turn when a comment may go into its input, or why not. */
export function commentTarget(
  turn: TurnView_Serialize | undefined,
  agents: readonly ReviewAgent[],
): { agent: ReviewAgent } | { reason: string } {
  if (!turn)
    return { reason: "Changes in this view belong to no single turn." };
  const name = displayAgent(turn.agent);
  if (turn.agent.toLowerCase() === "freebuff")
    return { reason: "Tyller never types into Freebuff." };
  const agent = agents.find(
    (item) =>
      item.pane === turn.pane &&
      item.provider?.toLowerCase() === turn.agent.toLowerCase(),
  );
  if (!agent)
    return { reason: `That ${name} is no longer open in this space.` };
  const state = agent.status ? stateText(agent.status) : "Starting";
  if (state === "Needs you")
    return { reason: `${name} is asking you something. Answer it first.` };
  if (state === "Ended" || state === "Starting")
    return { reason: `${name} is not ready for text.` };
  return { agent };
}

const GAVE_UP: Record<GaveUp, string> = {
  tooManyFiles: "more than 5,000 files changed",
  tooLarge: "the changed files are too large (over 96 MB)",
  slow: "reading the folder took too long",
};
export const gaveUpText = (reason: GaveUp) => GAVE_UP[reason];

const some = (paths: readonly string[]) =>
  paths.slice(0, 3).join(", ") +
  (paths.length > 3 ? ` and ${paths.length - 3} more` : "");

export function refusalText(refusal: UndoRefusal): string {
  switch (refusal.kind) {
    case "changed":
      return `Changed since this was shown: ${some(refusal.paths)}. Nothing was undone.`;
    case "staged":
      return `Staged changes that exist nowhere else would be lost: ${some(refusal.paths)}. Commit or unstage them first.`;
    case "conflict":
      return `Resolve the merge conflict first: ${some(refusal.paths)}.`;
    case "agentsWorking":
      return `${refusal.names.map(displayAgent).join(", ")} is still working in this folder. Wait until it is done or stop it.`;
    case "gone":
      return "This is no longer kept, so it cannot be brought back.";
    case "wholeFileOnly":
      return "This piece cannot be undone alone. Undo the whole file instead.";
    case "unsupported":
      return "This file cannot be undone here.";
    case "gaveUp":
      return `Nothing was undone: ${gaveUpText(refusal.reason)}.`;
  }
}

const isProblem = (error: unknown): error is PageProblem =>
  typeof (error as { kind?: unknown } | null)?.kind === "string";

export function problemText(error: unknown): string {
  if (!isProblem(error)) return errorMessage(error);
  switch (error.kind) {
    case "notGit":
      return "This folder is not in a Git repository.";
    case "notLocal":
      return "Reviewing works only for folders on this computer.";
    case "noGit":
    case "failed":
      return error.message;
    case "gaveUp":
      return `The changes cannot be shown: ${gaveUpText(error.reason)}.`;
    case "gone":
      return "This turn is no longer kept.";
    case "noBase":
      return "There is no branch to compare this one with.";
  }
}

export const STATUS_LETTER: Record<FileStatus, string> = {
  added: "A",
  untracked: "?",
  modified: "M",
  typeChanged: "M",
  deleted: "D",
  renamed: "R",
  copied: "R",
  unmerged: "U",
};

export const files = (count: number) =>
  `${count} ${count === 1 ? "file" : "files"}`;

export function clock(at: number): string {
  const date = new Date(at);
  const today = date.toDateString() === new Date().toDateString();
  return date.toLocaleString(
    [],
    today
      ? { hour: "2-digit", minute: "2-digit" }
      : { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" },
  );
}

export function turnLabel(turn: TurnView_Serialize): string {
  return `${displayAgent(turn.agent)} · ${clock(turn.startedAt)} · ${turn.running ? "working" : files(turn.files)}`;
}
