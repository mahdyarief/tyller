import {
  present,
  SHARED,
  isObject,
  type SaveResult,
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

export const resultText = (r: SaveResult) =>
  `${r.file} · ${r.status} ${r.error ?? ""}`;

export const NAME = /^[A-Za-z0-9_-]{1,64}$/;

export function summary(entry: ToolEntry): string {
  const fields = present(entry);
  const base = entry.url || entry.command || "Hidden";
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
  if (Object.keys(entry).some((key) => key !== "cwd" && !SHARED.includes(key)))
    return "Unsupported field.";
  if (command !== undefined && !text(command).trim()) return "Enter a command.";
  if ((url && (command || args || env || entry.cwd)) || (command && headers))
    return "Check transport.";
  if (
    url !== undefined &&
    (!URL.canParse(text(url)) ||
      !/^https?:\/\/[^/?#@]+(\/[^?#]*)?$/i.test(text(url)))
  )
    return "Use HTTP(S) without credentials, query or fragment.";
  if (args !== undefined && !Array.isArray(args)) return "Use a list.";
  for (const map of [env, headers]) {
    if (map !== undefined && !isObject(map)) return "Use a map.";
  }
  if (
    [args, env, headers].some((map) =>
      Object.values(map ?? {}).some((value) => typeof value !== "string"),
    )
  )
    return "Use strings only.";
  return "";
}

export const text = (value: unknown) =>
  typeof value === "string" ? value : "";

export const lines = (value: string) => (value ? value.split("\n") : []);

export const envText = (env: unknown) =>
  Object.entries((env ?? {}) as Record<string, unknown>)
    .map(([key, value]) => `${key}=${value}`)
    .join("\n");

export function parseEnv(value: string): Record<string, string> {
  const fields: Record<string, string> = Object.create(null);
  for (const line of lines(value)) {
    const at = line.indexOf("=");
    if (at > 0) fields[line.slice(0, at).trim()] = line.slice(at + 1);
  }
  return fields;
}
