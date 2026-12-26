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
    about: "Library documentation.",
    needs: "No key needed to begin. Freebuff also needs Node 20.18.1 or later.",
    entry: (agent) =>
      agent === "freebuff"
        ? npx("@upstash/context7-mcp")
        : { url: "https://mcp.context7.com/mcp" },
  },
  {
    name: "playwright",
    label: "Browser (Playwright)",
    about: "Browse and take screenshots.",
    needs: "Needs Node 20 or later.",
    window: true,
    entry: () => npx("@playwright/mcp@latest"),
  },
  {
    name: "chrome-devtools",
    label: "Chrome DevTools",
    about: "Debug web pages.",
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

/** Only compare fields projected by the host. A different group can also
 * reflect a change within an opaque field, even with identical projections. */
export function differences(variants: ToolRow[]): string[] {
  const fields = ["transport", ...SHARED, "cwd", "other"];
  return fields
    .filter((key) => {
      const values = variants.map(
        ({ entry }) => entry[key] ?? present(entry).includes(key),
      );
      return values.some((value) => value !== values[0]);
    })
    .map(fieldLabel);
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
  if (!entry.transport && !entry.url && !entry.command) return "";
  const transport = entry.transport ?? (entry.url ? "http" : "stdio");
  const allowed = file.capabilities?.transports;
  if (Array.isArray(allowed) && !allowed.includes(String(transport)))
    return `Does not support ${transport}`;
  if (!allowed && target.id === "freebuff" && transport !== "stdio")
    return "Takes only tools that start with a command";
  if (entry.other) return "Edit agent options in terminal";
  return "";
}

export function changedFields(entry: ToolEntry): string[] {
  return Object.keys(entry).map(fieldLabel);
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
      PROGRAMS[agent.id] ?? (agent.id === "antigravity" ? agent.id : undefined)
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
  hint?: string;
};

/** One line per file, with the agents that share it; then those without one. */
export function toolTargets(
  files: readonly ToolFile[],
  agents: readonly AgentProfile[],
  unsupported: ToolConfig["unsupported"] = [],
): ToolTarget[] {
  const reads = (file: ToolFile, agent: AgentProfile) =>
    Array.isArray(file.readers)
      ? file.readers.includes(agent.id)
      : toolAgent(agent) === file.agent;
  const known = files.map((file): ToolTarget => {
    const users = agents.filter((agent) => reads(file, agent));
    const own = users.find((agent) => agent.id === file.agent);
    return {
      id: file.agent,
      label:
        users.map((user) => user.label).join(", ") ||
        file.readers?.join(", ") ||
        file.agent,
      icon: own?.icon ?? "agent",
      file,
      commands: users
        .filter((agent) => agent.builtin && agent.enabled)
        .map((agent) => agent.command),
    };
  });
  const others = agents
    .filter((agent) => !files.some((file) => reads(file, agent)))
    .map(({ id, label, icon }) => ({
      id,
      label,
      icon,
      commands: [],
      hint: unsupported.find((item) => item.agent === id)?.hint,
    }));
  return [...known, ...others];
}

/** What to do after a tool was written, one line per agent. */
export function nextStep(
  name: string,
  entry: ToolEntry,
  target: ToolTarget,
): string {
  const { id, label } = target;
  const remote =
    (entry.url || entry.transport === "http") &&
    !entry.headers &&
    !present(entry).includes("headers");
  if (id === "claude")
    return `${label}: restart. Claude asks once to approve.${remote ? " Sign in via /mcp." : ""}`;
  if (id === "codex")
    return `${label}: restart in a project you trust.${remote ? ` Run codex mcp login ${name} if needed.` : ""}`;
  return `${label}: restart in a trusted project.${remote ? " Sign in if prompted." : ""}`;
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
