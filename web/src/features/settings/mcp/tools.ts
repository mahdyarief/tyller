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
  readers?: string[];
  scope?: "project" | "global";
  capabilities?: {
    readOnly?: boolean;
    transports?: string[];
  };
};
export type ToolConfig = {
  v: 2;
  files: ToolFile[];
  home: boolean;
  headless: boolean;
  unsupported?: { agent: string; hint: string }[];
  results?: SaveResult[];
  reloadFailed?: boolean;
};
export type Undo = { backup: string; published: string };
export type SaveResult = {
  agent: string;
  file: string;
  status: "saved" | "unchanged" | "failed" | "pending";
  undo?: Undo;
  error?: string;
};
export type FieldOperation =
  | { op: "replace"; value: unknown }
  | { op: "keep" | "clear" };
export type ToolEdit = {
  source?: { agent: string; revision: string; name: string };
  replaceVariant?: ToolEdit["source"];
  fields?: Record<string, FieldOperation>;
  keepAuthorization?: boolean;
};
export type ToolChange = {
  v: 2;
  allowShared?: boolean;
  allowGlobal?: boolean;
  agent: string;
  revision?: string;
  set?: Record<string, ToolEdit>;
  remove?: string[];
};
/** One line of the list: the same tool in one or more agents. */
export type ToolRow = { name: string; entry: ToolEntry; agents: string[] };

export type ToolGroup = ToolRow & { variants: ToolRow[] };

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
    about: "Library docs.",
    needs: "No key needed. Freebuff needs Node 20.18.1+.",
    entry: (agent) =>
      agent === "freebuff"
        ? npx("@upstash/context7-mcp")
        : { url: "https://mcp.context7.com/mcp" },
  },
  {
    name: "playwright",
    label: "Browser (Playwright)",
    about: "Browse and screenshot.",
    needs: "Node 20+ required.",
    window: true,
    entry: () => npx("@playwright/mcp@latest"),
  },
  {
    name: "chrome-devtools",
    label: "Chrome DevTools",
    about: "Debug web pages.",
    needs: "Chrome and Node 20.19 or 22.12+ required.",
    window: true,
    entry: () => npx("chrome-devtools-mcp@latest"),
  },
];

export const withoutWindow = (entry: ToolEntry): ToolEntry => ({
  ...entry,
  args: [...(entry.args as string[]), "--headless"],
});

export const SHARED = ["command", "args", "env", "url", "headers"];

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

/** Group only entries the host compared before projection. */
export function toolRows(files: readonly ToolFile[]): ToolGroup[] {
  const rows: ToolGroup[] = [];
  for (const file of files) {
    for (const [name, entry] of Object.entries(file.servers ?? {})) {
      let group = rows.find((row) => row.name === name);
      if (!group) {
        group = { name, entry, agents: [], variants: [] };
        rows.push(group);
      }
      group.agents.push(file.agent);
      const variant = group.variants.find(
        (row) => entry.group != null && row.entry.group === entry.group,
      );
      if (variant) variant.agents.push(file.agent);
      else group.variants.push({ name, entry, agents: [file.agent] });
    }
  }
  return rows.sort((a, b) => a.name.localeCompare(b.name));
}

export function present(entry: ToolEntry): string[] {
  return Array.isArray(entry.present) ? entry.present : [];
}

export function differences(variants: ToolRow[]): string[] {
  const changed = new Set<string>();
  for (const { entry } of variants) {
    for (const key of Object.values(
      entry.differences ?? {},
    ).flat() as string[]) {
      const field = key.split(".")[0];
      changed.add(
        field === "env" || field === "headers"
          ? "credentials"
          : fieldLabel(field),
      );
    }
  }
  return [...changed];
}

function fieldLabel(key: string) {
  const labels: Record<string, string> = {
    url: "endpoint",
    args: "arguments",
    cwd: "working directory",
    env: "environment",
    other: "other options",
  };
  return labels[key] ?? key;
}

export function fileLabel(file?: ToolFile): string {
  if (!file) return "";
  return file.scope ? `${file.file} · ${file.scope}` : file.file;
}

export function incompatibility(target: ToolTarget, entry: ToolEntry): string {
  const file = target.file;
  if (!file) return target.hint || "Tyller knows no project file for its tools";
  if (file.error || !file.revision) return "Its file cannot be read";
  if (file.capabilities?.readOnly) return "Read-only";
  const transport =
    entry.transport ?? (entry.url ? "http" : entry.command && "stdio");
  if (
    transport &&
    file.capabilities?.transports?.includes(String(transport)) === false
  )
    return `Does not support ${transport}`;
  return "";
}

export function changedFields(entry: ToolEntry): string[] {
  return Object.keys(entry).map(fieldLabel);
}

const PROGRAMS: Record<string, string> = {
  claude: "claude",
  codex: "codex",
  agy: "antigravity",
  antigravity: "antigravity",
  opencode: "opencode",
  // Both read the project file of Claude.
  openclaude: "claude",
  commandcode: "claude",
  kilo: "kilo",
};

/** The agent whose project file this one reads, if Tyller knows it. */
export function toolAgent(agent: AgentProfile): string | undefined {
  if (startsFreebuff(agent)) return "freebuff";
  const program = agent.builtin
    ? agent.id
    : (agent.integration ??
      agent.command.trim().split(/\s+/)[0].split("/").pop());
  return PROGRAMS[program ?? ""];
}

export type ToolTarget = {
  id: string;
  label: string;
  icon: AgentIconKey;
  file?: ToolFile;
  /** The start commands of the switched-on agents that read the file. */
  commands: string[];
  hint?: string;
};

/** One line per file, with the agents that share it; then those without one. */
export function toolTargets(
  files: readonly ToolFile[],
  agents: readonly AgentProfile[],
  unsupported: ToolConfig["unsupported"] = [],
): ToolTarget[] {
  const reads = (file: ToolFile, agent: AgentProfile) =>
    agent.builtin && file.readers
      ? file.readers.includes(agent.id)
      : toolAgent(agent) === file.agent;
  const known = files.map((file): ToolTarget => {
    const users = agents.filter((agent) => reads(file, agent));
    return {
      id: file.agent,
      label:
        users.map((user) => user.label).join(", ") ||
        file.readers?.join(", ") ||
        file.agent,
      icon: users.find((agent) => agent.id === file.agent)?.icon ?? "agent",
      file,
      commands: users.flatMap((agent) =>
        agent.builtin && agent.enabled ? [agent.command] : [],
      ),
    };
  });
  for (const agent of agents) {
    if (files.some((file) => reads(file, agent))) continue;
    const { id, label, icon } = agent;
    known.push({
      id,
      label,
      icon,
      commands: [],
      hint: unsupported.find((item) => item.agent === id)?.hint,
    });
  }
  return known;
}

/** What to do after a tool was written, one line per agent. */
export function nextStep(
  name: string,
  entry: ToolEntry,
  target: ToolTarget,
): string {
  const { id, label } = target;
  const remote =
    entry.url && !entry.headers && !present(entry).includes("headers");
  const restart = `${label}: restart.`;
  if (id === "claude")
    return (
      restart +
      " Claude asks once to approve." +
      (remote ? " Sign in via /mcp." : "")
    );
  if (id === "codex")
    return (
      restart +
      " Use a project you trust." +
      (remote ? ` Run codex mcp login ${name}.` : "")
    );
  return restart + (remote ? " Sign in if prompted." : "");
}

export const isObject = (value: unknown): value is Record<string, unknown> =>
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
  if (!isObject(value)) return "Use a JSON object.";
  const tools = isObject(value.mcpServers) ? value.mcpServers : value;
  const names = Object.keys(tools);
  const name = names[0];
  // {"env": {...}} alone is a tool that is not finished yet.
  if (SHARED.includes(name) || !isObject(tools[name])) return { entry: tools };
  if (names.length > 1) return "Paste one tool at a time.";
  return { name, entry: tools[name] };
}
