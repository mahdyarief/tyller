import type { AgentIconKey, AgentProfile } from "@/features/agents";
import { startsFreebuff } from "@/features/agents/lib/profiles";

/** Display fields from the host or values entered in a new draft. */
export type ToolEntry = Record<string, unknown>;
export type ToolFile = {
  agent: string;
  file: string;
  revision?: string;
  servers?: Record<string, ToolEntry>;
  error?: string;
  shared?: boolean;
};
export type ToolConfig = {
  v: 2;
  files: ToolFile[];
  home: boolean;
  headless: boolean;
  results?: SaveResult[];
  reloadFailed?: boolean;
};
export type Undo = { backup: string; published: string };
export type SaveResult = {
  agent: string;
  file: string;
  status: "saved" | "unchanged" | "failed" | "pending";
  undo?: Undo;
};
export type FieldOperation =
  | { op: "replace"; value: unknown }
  | { op: "keep" | "clear" };
export type ToolEdit = {
  source?: { agent: string; revision: string; name: string };
  fields?: Record<string, FieldOperation>;
  keepAuthorization?: boolean;
};
export type ToolChange = {
  v: 2;
  allowShared?: boolean;
  agent: string;
  revision?: string;
  set?: Record<string, ToolEdit>;
  remove?: string[];
};
/** One line of the list: the same tool in one or more agents. */
export type ToolRow = { name: string; entry: ToolEntry; agents: string[] };

export type Preset = {
  name: string;
  label: string;
  about: string;
  needs: string;
  /** Opens a window, which a computer without a screen cannot. */
  window?: boolean;
  entry(agent: string): ToolEntry;
};

const npx = (name: string): ToolEntry => ({
  command: "npx",
  args: ["-y", name],
});

export const PRESETS: readonly Preset[] = [
  {
    name: "context7",
    label: "Library docs (Context7)",
    about: "Current documentation of the libraries your code uses.",
    needs: "No key needed to begin. Freebuff also needs Node 20.18.1 or later.",
    entry: (agent) =>
      agent === "freebuff"
        ? npx("@upstash/context7-mcp")
        : { url: "https://mcp.context7.com/mcp" },
  },
  {
    name: "playwright",
    label: "Browser (Playwright)",
    about: "Opens web pages, clicks, types and takes pictures.",
    needs: "Needs Node 20 or later.",
    window: true,
    entry: () => npx("@playwright/mcp@latest"),
  },
  {
    name: "chrome-devtools",
    label: "Chrome DevTools",
    about: "Finds errors, slow parts and network trouble in a web page.",
    needs: "Needs Chrome and Node 20.19, 22.12 or later.",
    window: true,
    entry: () => npx("chrome-devtools-mcp@latest"),
  },
];

export const withoutWindow = (entry: ToolEntry): ToolEntry => ({
  ...entry,
  args: [...(entry.args as string[]), "--headless"],
});

const SHARED = ["command", "args", "env", "url", "headers"];

export function replaceFields(
  entry: ToolEntry,
): Record<string, FieldOperation> {
  return Object.fromEntries(
    Object.entries(entry).map(([key, value]) => [
      key,
      { op: "replace", value },
    ]),
  );
}

function sorted(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sorted);
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.entries(value)
        .sort(([a], [b]) => (a < b ? -1 : 1))
        .map(([key, item]) => [key, sorted(item)]),
    );
  return value;
}

const same = (a: unknown, b: unknown) =>
  JSON.stringify(sorted(a)) === JSON.stringify(sorted(b));

/** Group only entries the host compared before projection. */
export function toolRows(files: readonly ToolFile[]): ToolRow[] {
  const rows: ToolRow[] = [];
  for (const file of files)
    for (const [name, entry] of Object.entries(file.servers ?? {})) {
      const row = rows.find(
        (r) => r.name === name && r.entry.group === entry.group,
      );
      if (row) row.agents.push(file.agent);
      else rows.push({ name, entry, agents: [file.agent] });
    }
  return rows.sort((a, b) => a.name.localeCompare(b.name));
}

export function changedFields(before: ToolEntry, after: ToolEntry): string[] {
  const names: Record<string, string> = {
    args: "arguments",
    env: "environment",
    url: "address",
  };
  return [...new Set([...Object.keys(before), ...Object.keys(after)])]
    .filter((key) => !same(before[key], after[key]))
    .map((key) => names[key] ?? key);
}

const PROGRAMS: Record<string, string> = {
  claude: "claude",
  codex: "codex",
  agy: "antigravity",
  opencode: "opencode",
  // Both read the project file of Claude.
  openclaude: "claude",
  commandcode: "claude",
  // It reads the project file of OpenCode beside its own.
  kilo: "opencode",
};

/** The agent whose project file this one reads, if Tyller knows it. */
export function toolAgent(agent: AgentProfile): string | undefined {
  if (startsFreebuff(agent)) return "freebuff";
  if (agent.builtin)
    return (
      PROGRAMS[agent.id] ??
      Object.values(PROGRAMS).find((id) => id === agent.id)
    );
  const program = agent.command.trim().split(/\s+/)[0]?.split("/").pop() ?? "";
  return PROGRAMS[agent.integration ?? program];
}

export type ToolTarget = {
  id: string;
  label: string;
  icon: AgentIconKey;
  file?: ToolFile;
  /** The start commands of the switched-on agents that read the file. */
  commands: string[];
};

/** One line per file, with the agents that share it; then those without one. */
export function toolTargets(
  files: readonly ToolFile[],
  agents: readonly AgentProfile[],
): ToolTarget[] {
  const known = files.map((file): ToolTarget => {
    const users = agents.filter((agent) => toolAgent(agent) === file.agent);
    const own = users.find((agent) => agent.id === file.agent);
    return {
      id: file.agent,
      label: users.map((agent) => agent.label).join(", ") || file.agent,
      icon: own?.icon ?? "agent",
      file,
      commands: users
        .filter((agent) => agent.builtin && agent.enabled)
        .map((agent) => agent.command),
    };
  });
  const others = agents
    .filter((agent) => !files.some((file) => file.agent === toolAgent(agent)))
    .map(({ id, label, icon }) => ({ id, label, icon, commands: [] }));
  return [...known, ...others];
}

/** What to do after a tool was written, one line per agent. */
export function nextSteps(
  name: string,
  entry: ToolEntry,
  targets: readonly ToolTarget[],
  signIn: boolean,
): string[] {
  const remote = signIn && !!entry.url && !entry.headers;
  return targets.map(({ id, label }) => {
    if (id === "claude")
      return `${label}: start a new session. Claude asks once to approve the tool.${remote ? " If it needs sign-in, type /mcp there." : ""}`;
    if (id === "codex")
      return `${label}: start a new session. Codex reads this only in a project you trust.${remote ? ` If it needs sign-in, run codex mcp login ${name}.` : ""}`;
    return `${label}: start a new session.`;
  });
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === "object" && !Array.isArray(value);

/** Reads one tool, also as documentation shows it: inside its name, or inside
 * "mcpServers". Returns what is wrong as text. */
export function parseTool(
  text: string,
): { name?: string; entry: ToolEntry } | string {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return "Invalid JSON.";
  }
  if (isObject(value) && isObject(value.mcpServers)) value = value.mcpServers;
  if (!isObject(value)) return "Write one tool as a JSON object.";
  const inner = Object.entries(value);
  if (!inner.length || !inner.every(([, item]) => isObject(item)))
    return { entry: value };
  const [name, entry] = inner[0];
  // {"env": {...}} alone is a tool that is not finished yet.
  if (SHARED.includes(name)) return { entry: value };
  if (inner.length > 1) return "Paste one tool at a time.";
  return { name, entry: entry as ToolEntry };
}
