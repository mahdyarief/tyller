import type { QuestionAnswer_Deserialize } from "@/core/bindings";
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
export function questionsLeft(task: TaskItem) {
  return task.decision?.questions?.filter((q) => !q.answer) ?? [];
}
export function remainingLabel(task: TaskItem) {
  const count = questionsLeft(task).length;
  if (count) return count === 1 ? "1 question left" : `${count} questions left`;
}
export function rowKey(row: QuestionRow) {
  return `${row.revision}/${row.id}`;
}
