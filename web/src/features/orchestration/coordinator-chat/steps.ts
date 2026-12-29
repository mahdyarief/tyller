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

// The agent's own tools. Whether one succeeded is not recorded.
const native: Record<string, string> = {
  tool: "Use a tool",
  codemode: "Use a tool",
  search_tools: "Find a tool",
  Read: "Read file",
  read_file: "Read file",
  Write: "Write file",
  write_file: "Write file",
  Edit: "Edit file",
  edit_file: "Edit file",
  List: "List files",
  Shell: "Run command",
  Command: "Run command",
  bash: "Run command",
  Search: "Search files",
  Glob: "Search files",
  grep: "Search files",
  web_search: "Search the web",
  Fetch: "Open web page",
  web_fetch: "Open web page",
  Agent: "Use a helper",
  Vision: "View image",
};

type Item = HistoryEntry["record"]["item"];

export function action(name: string, completed = false) {
  return labels.get(name)?.[completed ? 1 : 0] ?? native[name] ?? name.replaceAll("_", " ");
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

/** What the host itself recorded, with how it ended. */
function recorded(row: HistoryEntry) {
  const actions: { name: string; label: string }[] = [];
  const pending = new Map<string, number>();
  for (const { item, request } of row.events) {
    if (item.kind === "tool") {
      if (item.summary.startsWith("Awaiting approval")) continue;
      if (item.summary.startsWith("Starting ·")) {
        pending.set(item.name, actions.length);
        actions.push({ name: item.name, label: action(item.name) });
        continue;
      }
      const label = action(item.name, item.allowed);
      const start = pending.get(item.name);
      if (start === undefined) actions.push({ name: item.name, label });
      else actions[start].label = label;
      pending.delete(item.name);
    } else if (item.kind === "effectStarted" || item.kind === "effectEnded") {
      if (item.operation.endsWith("_turn")) continue;
      const key = request ?? item.operation;
      if (item.kind === "effectStarted") {
        pending.set(key, actions.length);
        actions.push({ name: item.operation, label: action(item.operation) });
      } else {
        const start = pending.get(key);
        if (start !== undefined && item.success)
          actions[start].label = action(item.operation, true);
        pending.delete(key);
      }
    }
  }
  return actions;
}

type Part = { text: string } | { actions: { label: string; count: number }[] };

/** The work of a reply in order, without its final answer. */
export function replySteps(row: HistoryEntry) {
  const parts: Part[] = [];
  const act = (label: string) => {
    let part = parts.at(-1);
    if (!part || "text" in part) parts.push(part = { actions: [] });
    const last = part.actions.at(-1);
    if (last?.label === label) last.count++;
    else part.actions.push({ label, count: 1 });
  };
  const known = recorded(row);
  const { shape, written = "" } = row;
  if (!shape) {
    for (const { label } of known) act(label);
    return { count: known.length, parts };
  }
  const { start, end } = shape.answer ?? { start: written.length, end: written.length };
  let from = 0;
  const say = (to: number) => {
    for (const text of [written.slice(from, Math.min(to, start)), written.slice(Math.max(from, end), to)])
      if (text.trim()) parts.push({ text: text.trim() });
    from = Math.max(from, to);
  };
  for (const { label, at } of shape.steps) {
    say(at);
    // The host record of the same call knows how it ended.
    const match = known.findIndex(({ name }) => name === label);
    act(match < 0 ? action(label) : known.splice(match, 1)[0].label);
  }
  say(written.length);
  const more = shape.total - shape.steps.length;
  if (more) act(`${more} more`);
  return { count: shape.total, parts };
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
