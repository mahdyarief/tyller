import { readFileSync } from "node:fs";
import { resolve } from "node:path";

export function findProjectRoot(start: string = process.cwd()): string {
  let dir = start;
  for (let i = 0; i < 8; i++) {
    try {
      if (readFileSync(resolve(dir, "src-tauri", "Cargo.toml"), "utf8")) return dir;
    } catch {
      // keep walking
    }
    const parent = resolve(dir, "..");
    if (parent === dir) break;
    dir = parent;
  }
  return start;
}

const ALLOWLISTS = [
  ["src-tauri/src/modules/web_remote/app/invoke/allowlist.rs", "RELAY_ALLOWLIST"],
  ["src-tauri/src/modules/web_remote/app/scoped.rs", "SCOPED_COMMANDS"],
] as const;

export function loadAllowedCommands(): Set<string> {
  const root = findProjectRoot();
  const allowed = new Set<string>();
  for (const [file, name] of ALLOWLISTS) {
    const source = readFileSync(resolve(root, file), "utf8").replace(/\/\/.*$/gm, "");
    const declaration = new RegExp(
      `\\bconst\\s+${name}\\s*:\\s*&\\s*\\[\\s*&\\s*str\\s*\\]\\s*=\\s*&\\s*\\[([^\\]]*)\\]\\s*;`,
    );
    const entries = declaration.exec(source)?.[1];
    if (entries === undefined) throw new Error(`Missing ${name} in ${file}`);
    for (const [, command] of entries.matchAll(/"([^"]+)"/g)) {
      allowed.add(command);
    }
  }
  return allowed;
}

function snakeToCamel(s: string): string {
  return s.replace(/_([a-z])/g, (_, c) => c.toUpperCase());
}

export function isAllowedCommand(name: string): boolean {
  const allowed = loadAllowedCommands();
  if (allowed.has(name)) return true;
  // accept camelCase input by converting
  const snake = name.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
  if (allowed.has(snake)) return true;
  return false;
}

export function makeGuardedCommand(
  overrides: Record<string, (...args: unknown[]) => unknown> = {},
): unknown {
  const allowed = loadAllowedCommands();
  const allowedCamel = new Set([...allowed].map(snakeToCamel));
  return new Proxy({ ...overrides }, {
    get(target, prop) {
      if (typeof prop === "symbol") return (target as Record<string | symbol, unknown>)[prop];
      if (prop in target) return (target as Record<string | symbol, unknown>)[prop];
      const name = String(prop);
      if (allowedCamel.has(name) || allowed.has(name)) {
        return async (..._args: unknown[]) => null;
      }
      return async (..._args: unknown[]) => {
        throw new Error(`${name} is not permitted in remote mode`);
      };
    },
  });
}

export function buildCommandsMock(overrides: Record<string, (...args: unknown[]) => unknown> = {}): unknown {
  const cmd = makeGuardedCommand(overrides);
  return cmd;
}
