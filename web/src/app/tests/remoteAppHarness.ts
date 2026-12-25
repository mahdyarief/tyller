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

const RUST_FILES = [
  "src-tauri/src/modules/web_remote/app/invoke.rs",
  "src-tauri/src/modules/web_remote/app/scoped.rs",
];

function parseArrayLiteral(src: string, startIndex: number): string[] {
  let i = startIndex;
  const out: string[] = [];
  // scan until matching closing bracket at depth 0
  let depth = 1;
  while (i < src.length && depth > 0) {
    const ch = src[i];
    if (ch === "[") depth++;
    else if (ch === "]") {
      depth--;
      if (depth === 0) break;
    } else if (ch === '"' && depth === 1) {
      // read string
      let j = i + 1;
      let s = "";
      while (j < src.length && src[j] !== '"') {
        s += src[j];
        j++;
      }
      out.push(s);
      i = j;
    }
    i++;
  }
  return out;
}

export function loadAllowedCommands(): Set<string> {
  const root = findProjectRoot();
  const set = new Set<string>();
  for (const rel of RUST_FILES) {
    const full = resolve(root, rel);
    let src = "";
    try {
      src = readFileSync(full, "utf8");
    } catch {
      continue;
    }
    // parse any const NAME: &[&str] = &[ ... ]
    const re = /const\s+(\w+)\s*:\s*&\[&str\]\s*=\s*&\[/g;
    let m: RegExpExecArray | null = re.exec(src);
    while (m !== null) {
      const arr = parseArrayLiteral(src, m.index + m[0].length);
      for (const c of arr) set.add(c);
      // advance
      re.lastIndex = m.index + m[0].length;
      m = re.exec(src);
    }
  }
  return set;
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
