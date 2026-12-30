import type { TaskItem } from "../workerSessionModel";

function normalize(text: string) {
  // Rust debug strings escape e.g. combining marks and emoji joiners.
  // Skip escaped backslashes so a literal Unicode escape stays literal.
  return text.replace(/\\\\|\\u\{([a-f0-9]{1,6})\}/g, (s, hex) => {
    const code = Number.parseInt(hex, 16);
    return code > 127 && code <= 0x10ffff ? String.fromCodePoint(code) : s;
  });
}

/** Compare with QuestionRow::line for Activity, or the complete wake for chat.
 * Never reconstruct missing rows or substitute a newer answer. */
export function displayAnswer(task: TaskItem, text: string, group = false) {
  const d = task.decision;
  if (!d?.questions?.length || (group && (!d.answer || d.confirm))) return;
  const input = normalize(text);
  const quote = JSON.stringify;
  const lines: string[] = [];
  const labels: string[] = [];
  for (const { id, question, answer } of d.questions) {
    if (!answer) {
      if (group) return;
      continue;
    }
    const value = answer.text
      ? quote(answer.text)
      : `[${answer.selected.map((s) => quote(s)).join(", ")}]`;
    const line = `[${id}] ${quote(question)} ${value}`;
    const label = `${question}\n${answer.text ?? `• ${answer.selected.join("\n• ")}`}`;
    if (!group && input === line) return label;
    lines.push(line);
    labels.push(label);
  }
  if (!group) return;
  const title = `Task #${task.id}`;
  const raw = `${title} (${quote(task.title)})\nQuestion: ${quote(d.question)}\nMy answer: ${lines.join("\n")}`;
  if (input === raw)
    return `${title} · ${task.title}\n${d.question}\n\n${labels.join("\n\n")}`;
}
