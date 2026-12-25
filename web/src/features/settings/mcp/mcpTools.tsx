import { type Preset, type ToolConfig, type ToolEntry, type ToolRow } from "./tools";

export type View =
  | { kind: "pick" }
  | { kind: "preset"; preset: Preset }
  | { kind: "custom" }
  | { kind: "edit" | "agents" | "remove"; row: ToolRow };

export const EMPTY: ToolConfig = { files: [], home: false, headless: false };

export const NAME = /^[A-Za-z0-9_-]{1,64}$/;

export const summary = (entry: ToolEntry) =>
  typeof entry.url === "string"
    ? entry.url
    : [entry.command, ...(Array.isArray(entry.args) ? entry.args : [])].join(
        " ",
      );

export const pretty = (entry: ToolEntry) => JSON.stringify(entry, null, 2);

export const text = (value: unknown) => (typeof value === "string" ? value : "");

export const lines = (value: string) =>
  value
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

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
