import type { HistoryEntry } from "./history";

const labels = new Map<string, [string, string]>([
  ["task_list", ["Read tasks", "Read tasks"]],
  ["task_create", ["Create task", "Created task"]],
  ["task_update", ["Update task", "Updated task"]],
  ["task_send", ["Send message", "Sent message"]],
  ["agent_list", ["List workers", "Listed workers"]],
  ["agent_status", ["Check worker", "Checked worker"]],
  ["agent_spawn", ["Start worker", "Started worker"]],
  ["agent_assign", ["Assign worker", "Assigned worker"]],
  ["file_read", ["Read file", "Read file"]],
  ["file_write", ["Write file", "Wrote file"]],
  ["recipe_run", ["Run recipe", "Ran recipe"]],
  ["memory_list", ["List notes", "Listed notes"]],
  ["memory_read", ["Read memory", "Read memory"]],
  ["memory_remember", ["Save memory", "Saved memory"]],
  ["memory_update", ["Update memory", "Updated memory"]],
  ["memory_forget", ["Forget memory", "Forgot memory"]],
  ["memory_write", ["Write memory", "Wrote memory"]],
]);

type Item = HistoryEntry["record"]["item"];

export function action(name: string, completed = false) {
  return labels.get(name)?.[completed ? 1 : 0] ?? name.replaceAll("_", " ");
}

export function failureLabel(item: Item) {
  if (item.kind === "effectEnded" && !item.success && !item.operation.endsWith("_turn"))
    return `Failed · ${action(item.operation)}`;
  if (item.kind === "tool" && !item.allowed) {
    if (item.summary.startsWith("Awaiting approval")) return;
    if (item.summary.startsWith("Failed ·")) return item.summary;
    return [action(item.name), "denied", item.summary].filter(Boolean).join(" · ");
  }
}

export function turnSteps(row: HistoryEntry) {
  const actions: string[] = [];
  const pending = new Map<string, number>();
  for (const { item, request } of row.events) {
    if (item.kind === "tool") {
      if (item.summary.startsWith("Awaiting approval")) continue;
      if (item.summary.startsWith("Starting ·")) {
        pending.set(item.name, actions.length);
        actions.push(action(item.name));
        continue;
      }
      const label = action(item.name, item.allowed);
      const start = pending.get(item.name);
      if (start === undefined) actions.push(label);
      else actions[start] = label;
      pending.delete(item.name);
    } else if (item.kind === "effectStarted" || item.kind === "effectEnded") {
      if (item.operation.endsWith("_turn")) continue;
      const key = request ?? item.operation;
      if (item.kind === "effectStarted") {
        pending.set(key, actions.length);
        actions.push(action(item.operation));
      } else {
        const start = pending.get(key);
        if (start !== undefined && item.success)
          actions[start] = action(item.operation, true);
        pending.delete(key);
      }
    }
  }
  const steps: { label: string; count: number }[] = [];
  for (const label of actions) {
    const last = steps.at(-1);
    if (last?.label === label) last.count++;
    else steps.push({ label, count: 1 });
  }
  return { count: actions.length, steps };
}

export function groupedFailures(row: HistoryEntry) {
  const groups: { label: string; count: number; name: string }[] = [];
  let last: (typeof groups)[number] | undefined;
  for (const { item } of row.events) {
    const label = failureLabel(item);
    if (!label) {
      last = undefined;
      continue;
    }
    const name = item.kind === "tool" ? item.name : "";
    if (last?.label === label && last.name === name) last.count++;
    else {
      last = { label, name, count: 1 };
      groups.push(last);
    }
  }
  return groups;
}
