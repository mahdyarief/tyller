export type ImportKind = "static" | "dynamic" | "require";

export type RawImport = {
  specifier: string;
  kind: ImportKind;
};

export type TsConfig = {
  baseUrl: string | null;
  paths: Record<string, string[]>;
};

export const EMPTY_CONFIG: TsConfig = { baseUrl: null, paths: {} };

export const SOURCE_EXTENSIONS = [
  ".ts",
  ".tsx",
  ".mts",
  ".cts",
  ".js",
  ".jsx",
  ".mjs",
  ".cjs",
];

const IGNORED_DIRS = new Set([
  "node_modules",
  ".git",
  "dist",
  "dist-ssr",
  "build",
  "out",
  "coverage",
  ".next",
  ".turbo",
  ".cache",
  "vendor",
  "target",
]);

const IGNORED_FILE = /\.(?:min|bundle)\.(?:js|cjs|mjs)$/i;

/** True when no static analysis should touch the workspace-relative path. */
export function isIgnored(rel: string): boolean {
  const parts = rel.replace(/\\/g, "/").split("/").filter(Boolean);
  if (!parts.length) return true;
  const file = parts[parts.length - 1];
  if (IGNORED_FILE.test(file)) return true;
  return parts.some(
    (part, index) =>
      part.startsWith(".") && !(index === 0 && part === ".storybook"),
  )
    ? true
    : parts.slice(0, -1).some((part) => IGNORED_DIRS.has(part));
}

/** Removes JS/TS comments while keeping string and template literals intact. */
export function stripComments(source: string): string {
  let out = "";
  let i = 0;
  let quote: string | null = null;
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];
    if (quote) {
      out += ch;
      if (ch === "\\" && next) {
        out += next;
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
      i++;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === "`") {
      quote = ch;
      out += ch;
      i++;
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < source.length && source[i] !== "\n") i++;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < source.length && !(source[i] === "*" && next2(source, i))) {
        if (source[i] === "\n") out += "\n";
        i++;
      }
      i = Math.min(source.length, i + 2);
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

function next2(source: string, i: number): boolean {
  return source[i] === "*" && source[i + 1] === "/";
}

type Masked = { masked: string; literals: string[] };

function mask(source: string): Masked {
  let out = "";
  const literals: string[] = [];
  let i = 0;
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];
    if (ch === '"' || ch === "'" || ch === "`") {
      const quote = ch;
      let j = i + 1;
      let body = "";
      while (j < source.length && source[j] !== quote) {
        if (source[j] === "\\" && j + 1 < source.length) {
          body += source[j + 1];
          j += 2;
          continue;
        }
        body += source[j++];
      }
      literals.push(body);
      out += `\u0000${literals.length - 1}\u0000`;
      i = j + 1;
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < source.length && source[i] !== "\n") i++;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (
        i < source.length &&
        !(source[i] === "*" && source[i + 1] === "/")
      ) {
        i++;
      }
      i += 2;
      continue;
    }
    out += ch;
    i++;
  }
  return { masked: out, literals };
}

const MARK = "\\u0000(\\d+)\\u0000";

/** Extracts static, dynamic (string-literal) and require specifiers. */
export function parseImports(source: string): {
  imports: RawImport[];
  dynamicUnresolved: number;
} {
  const { masked, literals } = mask(source);
  const imports: RawImport[] = [];
  const seen = new Set<string>();
  const push = (match: RegExpMatchArray, kind: ImportKind) => {
    const specifier = literals[Number(match[1])];
    if (specifier === undefined) return;
    const key = `${kind}:${specifier}`;
    if (seen.has(key)) return;
    seen.add(key);
    imports.push({ specifier, kind });
  };
  for (const match of masked.matchAll(
    new RegExp(`\\bimport\\s*${MARK}`, "g"),
  )) {
    push(match, "static");
  }
  for (const match of masked.matchAll(
    new RegExp(`\\b(?:import|export)\\b[^;\\u0000]*?\\bfrom\\s*${MARK}`, "g"),
  )) {
    push(match, "static");
  }
  for (const match of masked.matchAll(
    new RegExp(`\\bimport\\s*\\(\\s*${MARK}\\s*\\)`, "g"),
  )) {
    push(match, "dynamic");
  }
  for (const match of masked.matchAll(
    new RegExp(`\\brequire\\s*\\(\\s*${MARK}\\s*\\)`, "g"),
  )) {
    push(match, "require");
  }
  const dynamicUnresolved = Array.from(
    masked.matchAll(/\bimport\s*\((?!\s*\u0000)/g),
  ).length;
  return { imports, dynamicUnresolved };
}

export function parseTsConfig(text: string): TsConfig | null {
  try {
    const json = stripComments(text).replace(/,(\s*[}\]])/g, "$1");
    const value = JSON.parse(json) as {
      compilerOptions?: {
        baseUrl?: unknown;
        paths?: Record<string, unknown>;
      };
    };
    const options = value.compilerOptions ?? {};
    const paths: Record<string, string[]> = {};
    if (options.paths && typeof options.paths === "object") {
      for (const [key, targets] of Object.entries(options.paths)) {
        if (Array.isArray(targets)) {
          const list = targets.filter(
            (item): item is string => typeof item === "string",
          );
          if (list.length) paths[key] = list;
        }
      }
    }
    return {
      baseUrl:
        typeof options.baseUrl === "string" && options.baseUrl.trim()
          ? options.baseUrl.trim()
          : null,
      paths,
    };
  } catch {
    return null;
  }
}

export type AliasMatch = { path: string; external: false } | { external: true };

function toPosix(path: string): string {
  return path.replace(/\\/g, "/");
}

/** Normalizes `.` and `..` without touching the filesystem. */
export function normalizeRel(path: string): string | null {
  const parts: string[] = [];
  for (const part of toPosix(path).split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (!parts.length) return null;
      parts.pop();
      continue;
    }
    parts.push(part);
  }
  return parts.length ? parts.join("/") : null;
}

export function dirname(path: string): string {
  const index = path.lastIndexOf("/");
  return index <= 0 ? "" : path.slice(0, index);
}

function joinRel(from: string, to: string): string | null {
  return normalizeRel(from ? `${from}/${to}` : to);
}

/**
 * Maps an import specifier to a workspace-relative candidate path, or returns
 * null when it cannot be resolved statically (bare package, unknown alias).
 */
export function specifierTarget(
  importer: string,
  specifier: string,
  config: TsConfig,
): { candidate: string; maybeInternal: boolean } | null {
  const clean = specifier.split(/[?#]/)[0];
  if (!clean) return null;
  if (clean.startsWith("./") || clean.startsWith("../")) {
    const candidate = joinRel(dirname(importer), clean);
    return candidate ? { candidate, maybeInternal: true } : null;
  }
  if (clean.startsWith("/")) return null;
  const { baseUrl, paths } = config;
  for (const [pattern, targets] of Object.entries(paths)) {
    const star = pattern.indexOf("*");
    if (star < 0) {
      if (pattern !== clean) continue;
      for (const target of targets) {
        const candidate = joinRel(
          baseUrl ? (normalizeRel(baseUrl) ?? "") : "",
          target,
        );
        if (candidate) return { candidate, maybeInternal: true };
      }
      continue;
    }
    const head = pattern.slice(0, star);
    const tail = pattern.slice(star + 1);
    if (!clean.startsWith(head) || !clean.endsWith(tail)) continue;
    const middle = clean.slice(head.length, clean.length - tail.length);
    for (const target of targets) {
      const replaced = target.replace("*", middle);
      const candidate = joinRel(
        baseUrl ? (normalizeRel(baseUrl) ?? "") : "",
        replaced,
      );
      if (candidate) return { candidate, maybeInternal: true };
    }
  }
  if (baseUrl) {
    const candidate = joinRel(normalizeRel(baseUrl) ?? "", clean);
    if (candidate) return { candidate, maybeInternal: false };
  }
  return null;
}

function swapJsExtension(path: string): string[] {
  const swapped: string[] = [];
  for (const [from, to] of [
    [".js", [".ts", ".tsx"]],
    [".jsx", [".tsx", ".ts"]],
    [".mjs", [".mts", ".ts"]],
    [".cjs", [".cts", ".ts"]],
  ] as const) {
    if (path.endsWith(from)) {
      for (const ext of to) swapped.push(path.slice(0, -from.length) + ext);
    }
  }
  return swapped;
}

/** Resolves a candidate against known workspace files with TS extension rules. */
export function resolveCandidate(
  candidate: string,
  files: Set<string>,
): string | null {
  const attempts = [candidate];
  for (const ext of SOURCE_EXTENSIONS) attempts.push(candidate + ext);
  attempts.push(...swapJsExtension(candidate));
  for (const ext of SOURCE_EXTENSIONS)
    attempts.push(`${candidate}/index${ext}`);
  for (const attempt of attempts) {
    if (files.has(attempt)) return attempt;
  }
  return null;
}
