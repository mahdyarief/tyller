import type { QuestionAnswer_Deserialize } from "@/core/bindings";
import type { WorkerSession } from "../WorkerPanel";
import type { TaskItem } from "../workerSessionModel";

export type Selection = Pick<QuestionAnswer_Deserialize, "selected" | "text">;
export type QuestionRow = {
  id: string;
  revision: number;
  question: string;
  detail?: string;
  choices: string[];
  recommended?: string;
  multiple: boolean;
  allowText: boolean;
  answer?: Selection;
};
/** Keep question cards and history scoped to the same conversation. */
export function tasksForChat(
  session: WorkerSession | undefined,
  belongs: (task: number) => boolean,
) {
  return session?.catalog?.()?.tasks?.filter((task) => belongs(task.id));
}

export function questionsLeft(task: TaskItem) {
  return task.decision?.questions?.filter((q) => !q.answer) ?? [];
}
export function remainingLabel(task: TaskItem) {
  const count = questionsLeft(task).length;
  if (count) return count === 1 ? "1 question left" : `${count} questions left`;
}
/** When the question was asked: its record in the chat, else the task while
 * nothing has changed since. A later change hides when the host asked. */
export function askedAt(task: TaskItem, recorded?: number) {
  if (recorded !== undefined) return recorded;
  if (task.revision === task.decision?.revision) return task.updatedAt;
}
/** "3 options · 1 recommended", without the parts that the question lacks. */
export function optionCounts(task: TaskItem) {
  const { choices = [], recommended } = task.decision ?? {};
  if (!choices.length) return;
  const options =
    choices.length === 1 ? "1 option" : `${choices.length} options`;
  return recommended && choices.includes(recommended)
    ? `${options} · 1 recommended`
    : options;
}
export function rowKey(row: QuestionRow) {
  return `${row.revision}/${row.id}`;
}
