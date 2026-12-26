import {
  present,
  type Preset,
  type ToolConfig,
  type ToolEntry,
  type ToolRow,
  type ToolGroup,
} from "./tools";

export type View =
  | { kind: "pick" }
  | { kind: "preset"; preset: Preset }
  | { kind: "custom" }
  | { kind: "compare"; group: ToolGroup }
  | { kind: "apply"; row: ToolRow }
  | { kind: "edit" | "agents" | "remove"; row: ToolRow };

export const EMPTY: ToolConfig = {
  v: 2,
  files: [],
  home: false,
  headless: false,
};

export const NAME = /^[A-Za-z0-9_-]{1,64}$/;

export function summary(entry: ToolEntry): string {
  const fields = present(entry);
  const base =
    entry.url ||
    entry.command ||
    (entry.transport === "http" ? "Hidden endpoint" : "Hidden command");
  const hidden = fields.filter((key) => key !== "command" && key !== "url");
  if (entry.other) hidden.push("options");
  if (entry.url) hidden.push("path");
  const credentials = fields.includes("env") || fields.includes("headers");
  return [
    base,
    hidden.length && `${hidden.join(", ")} hidden`,
    credentials && "Credentials set separately",
  ]
    .filter(Boolean)
    .join(" · ");
}

export function draftError(entry: ToolEntry): string {
  const { command, url, args, env, headers } = entry;
  if (
    Object.keys(entry).some(
      (key) =>
        !["command", "args", "env", "url", "headers", "cwd"].includes(key),
    )
  )
    return "Unsupported field.";
  if (command !== undefined && !text(command).trim()) return "Enter a command.";
  if (command && url) return "Choose one command or URL.";

  if (url !== undefined) {
    const address = text(url);
    if (
      !URL.canParse(address) ||
      !/^https?:\/\/[^/?#@]+(\/[^?#]*)?$/i.test(address)
    )
      return "Use HTTP(S) without credentials, query or fragment.";
  }
  if (
    args !== undefined &&
    (!Array.isArray(args) || args.some((arg) => typeof arg !== "string"))
  )
    return "Arguments must be strings.";
  if ((url && (args || env || entry.cwd)) || (command && headers))
    return "Check transport.";
  for (const map of [env, headers]) {
    if (
      map !== undefined &&
      (!map ||
        typeof map !== "object" ||
        Array.isArray(map) ||
        Object.values(map).some((value) => typeof value !== "string"))
    )
      return "Expected a map of strings.";
  }
  return "";
}

export const pretty = (entry: ToolEntry) => JSON.stringify(entry, null, 2);

export const text = (value: unknown) =>
  typeof value === "string" ? value : "";

export const lines = (value: string) => (value ? value.split("\n") : []);

export const envText = (env: unknown) =>
  Object.entries((env ?? {}) as Record<string, unknown>)
    .map(([key, value]) => `${key}=${value}`)
    .join("\n");

export function parseEnv(value: string): Record<string, string> {
  return Object.fromEntries(
    lines(value)
      .filter((line) => line.indexOf("=") > 0)
      .map((line) => {
        const at = line.indexOf("=");
        return [line.slice(0, at).trim(), line.slice(at + 1)];
      }),
  );
}
