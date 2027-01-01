// Guards the rules in docs/contributing/code-standards.md: source files stay
// within size limits, names follow conventions and web violations decrease.
// What already broke a rule is listed in code-standards-baseline.json, and
// that list may only shrink.
//
// CLI:  node scripts/check-code-standards.mjs            (exits 1 on a violation)
//       node scripts/check-code-standards.mjs --update   (lowers and removes
//       baseline entries; never adds or raises one)
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const MAX_LINES = 500;
const MAX_TOKENS = 5000;
const require = createRequire(import.meta.url);
const BASELINE = "scripts/code-standards-baseline.json";

const CODE = /\.(rs|tsx?|mts|cts|[mc]?js|css|py|sh|bash|zsh|fish|swift|zig)$/;

const TEST =
  /(^|\/)(tests|test|__tests__)\/|(^|\/)tests\.rs$|_tests\.rs$|\.(test|bench)\.[a-z]+$/;

const GENERATED = [
  /^web\/src\/core\/(bindings|\w+Bindings)\.ts$/,
  /^src-tauri\/crates\/tyller-vt-sys\/src\/bindings\.rs$/,
  // Vendored.
  /^packages\/ghostty-core\/lib\/official\//,
];

// Lookup tables without logic: splitting them would only scatter the rows.
const DATA_TABLES = [
  "web/src/core/file-icons/fileIcons.ts",
  "web/src/core/file-icons/folderIcons.ts",
];

const isGenerated = (path) => GENERATED.some((pattern) => pattern.test(path));

// rustfmt puts the attribute, the `mod` line and the closing brace at column 0.
// A block that is not laid out that way is counted, so the check errs strict.
const RUST_INLINE_TESTS =
  /^#\[cfg\((?:test|all\(test, .*\))\)\]\n(?:#\[.*\]\n)*(?:pub(?:\(.*\))? )?mod (?:\w+_)?tests \{\n[\s\S]*?^\}\n?/gm;

function productionSource(path, text) {
  return path.endsWith(".rs")
    ? text.replaceAll("\r\n", "\n").replace(RUST_INLINE_TESTS, "")
    : text;
}

export function countLines(path, text) {
  const source = productionSource(path, text);
  if (source === "") return 0;
  return source.split("\n").length - (source.endsWith("\n") ? 1 : 0);
}

const KEBAB = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const SNAKE = /^[a-z0-9]+(_[a-z0-9]+)*$/;
const CAMEL = /^[a-z][A-Za-z0-9]*$/;
const PASCAL = /^[A-Z][A-Za-z0-9]*$/;

const exportsName = (text, name) =>
  new RegExp(
    `^export (default )?(abstract )?(async )?(class|function|const|type|interface|enum) ${name}\\b`,
    "m",
  ).test(text);

/** What the file should be called, or null when its name is fine. */
function fileNameProblem(path, text) {
  const [stem] = basename(path).split(".");
  // Vite's own name for its type reference.
  if (basename(path) === "vite-env.d.ts") return null;
  const expect = (pattern, name) => (pattern.test(stem) ? null : name);

  if (/\.(rs|zig|py)$/.test(path)) return expect(SNAKE, "snake_case");
  if (path.endsWith(".swift")) {
    return stem === "main" ? null : expect(PASCAL, "PascalCase");
  }
  if (path.startsWith("src-tauri/")) return expect(SNAKE, "snake_case");
  if (path.endsWith(".css") || !/^(web|packages)\//.test(path)) {
    return expect(KEBAB, "kebab-case");
  }
  if (path.startsWith("web/src/ui/") && !TEST.test(path)) {
    return expect(KEBAB, "kebab-case");
  }
  // A test is named after its subject, whichever way that is written.
  if (TEST.test(path)) {
    return CAMEL.test(stem) || PASCAL.test(stem) || KEBAB.test(stem)
      ? null
      : "the name of the file it tests";
  }
  if (path.endsWith(".tsx")) {
    return stem === "main" ? null : expect(PASCAL, "PascalCase");
  }
  if (PASCAL.test(stem)) {
    return exportsName(text, stem)
      ? null
      : `camelCase, or an export called ${stem}`;
  }
  return expect(CAMEL, "camelCase");
}

/** The same for a folder, given its full path. */
function folderNameProblem(folder) {
  const name = basename(folder);
  if (name === "__tests__") return null;
  const snake =
    folder.startsWith("src-tauri/") &&
    !/^src-tauri\/crates\/[^/]+$/.test(folder);
  if (snake) return SNAKE.test(name) ? null : "snake_case";
  return KEBAB.test(name) ? null : "kebab-case";
}

/** Windows and macOS read `./TaskLinks` and `./taskLinks` as one module. */
function caseCollisions(paths) {
  const seen = new Map();
  const errors = [];
  for (const path of paths) {
    const module = path.replace(/\.[mc]?[jt]sx?$/, "");
    const key = module.toLowerCase();
    const other = seen.get(key);
    if (!other) seen.set(key, { module, path });
    else if (other.module !== module) {
      errors.push(`${path}: differs from ${other.path} only in upper and lower case`);
    }
  }
  return errors;
}

// Parse JSX so comments, strings and unrelated objects do not count.
function nativeCalls(path, text) {
  const ts = require("typescript");
  const tree = ts.createSourceFile(path, text, ts.ScriptTarget.Latest);
  const names = new Set();
  for (const node of tree.statements) {
    if (!ts.isImportDeclaration(node)) continue;
    if (!/(^|\/)(commands|bindings|\w+Bindings)$/.test(node.moduleSpecifier.text)) continue;
    const imports = node.importClause?.namedBindings;
    if (!imports || !ts.isNamedImports(imports)) continue;
    for (const item of imports.elements) {
      if ((item.propertyName ?? item.name).text === "commands") {
        names.add(item.name.text);
      }
    }
  }
  if (!names.size) return 0;
  let count = 0;
  function visit(node) {
    if (ts.isCallExpression(node) && isCommand(node.expression)) count++;
    ts.forEachChild(node, visit);
  }
  function isCommand(callee) {
    if (!ts.isPropertyAccessExpression(callee) && !ts.isElementAccessExpression(callee)) return false;
    return ts.isIdentifier(callee.expression) && names.has(callee.expression.text);
  }
  visit(tree);
  return count;
}

// Isolate this rule so Biome's ordinary lint pass can still reject all errors.
function nestedTernaries() {
  const json = execFileSync(process.execPath, [
    require.resolve("@biomejs/biome/bin/biome"),
    "lint", "--only=style/noNestedTernary", "--max-diagnostics=none",
    "--reporter=json", "web",
  ], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 32 * 1024 * 1024 });
  const counts = {};
  for (const diagnostic of JSON.parse(json).diagnostics) {
    if (diagnostic.category !== "lint/style/noNestedTernary") continue;
    const path = diagnostic.location.path.replaceAll("\\", "/");
    counts[path] = (counts[path] ?? 0) + 1;
  }
  return counts;
}

const MODULES = "src-tauri/src/modules/";
const BOT = `${MODULES}workspace_state/coordinator_bot/`;
const WORKERS = `${MODULES}agent_adapters/workers.rs`;
const USAGE = `${MODULES}agent_usage/`;
// The shared Coordinator flow, the start of a worker and the Usage panel. The
// registries and an engine's own files may name it. The rest asks its entry.
const SHARED_FLOW = new RegExp(
  `^(${BOT}|${USAGE}|${MODULES}agent_adapters/|${MODULES}workspace_state/(worker_host/|worker_tabs\\.rs))`,
);

/** Names come from the registries, so a new engine is covered without an edit here. */
function brandPattern(files) {
  const all = (path, pattern) => [...(files[path] ?? "").matchAll(pattern)];
  const engines = all(`${BOT}registry/mod.rs`, /pub const (\w+): Self = Self::new\("(\w+)"\)/g);
  const ids = new Set([
    ...engines.map(([, , id]) => id),
    ...all(WORKERS, /^ {8}(?:id|program): "([\w-]+)"/gm).map(([, id]) => id),
    ...all(`${USAGE}agents.rs`, /^ {8}provider: "([\w-]+)"/gm).map(([, id]) => id),
  ]);
  if (!ids.size) return null;
  const names = engines.map(([, name]) => `\\bChatEngine::${name}\\b`);
  return new RegExp([...names, `(["'])(?:${[...ids].join("|")})\\1`].join("|"), "g");
}

function measureBrands(files) {
  const pattern = brandPattern(files);
  // The last three below BOT hold only tests.
  const own = new RegExp(
    `^(${BOT}(registry/|codex|claude/|acp/(?!mod|selection|activity|client|effort)|` +
      "launch/sandbox|launch/extra/provider|launch/live|launch/fallback|runner/integration)|" +
      `${WORKERS}|${USAGE}(agents[./]|quota/(claude|codex|agy|commandcode)\\.rs))`,
  );
  const counts = {};
  if (!pattern) return counts;
  for (const [path, text] of Object.entries(files)) {
    if (!/\.(rs|py)$/.test(path) || !SHARED_FLOW.test(path)) continue;
    if (own.test(path) || TEST.test(path)) continue;
    const found = productionSource(path, text).match(pattern);
    if (found) counts[path] = found.length;
  }
  return counts;
}

function measure(files) {
  const size = {};
  const tokens = {};
  const commands = {};
  const naming = {};
  const folders = new Set();
  for (const [path, text] of Object.entries(files)) {
    if (!CODE.test(path) || isGenerated(path)) continue;

    if (!TEST.test(path) && !DATA_TABLES.includes(path)) {
      const estimate = Math.ceil(Buffer.byteLength(productionSource(path, text)) / 4);
      if (estimate > MAX_TOKENS) tokens[path] = estimate;
      const lines = countLines(path, text);
      if (lines > MAX_LINES) size[path] = lines;
    }

    if (path.endsWith(".tsx")) {
      const calls = nativeCalls(path, text);
      if (calls) commands[path] = calls;
    }
    const problem = fileNameProblem(path, text);
    if (problem) naming[path] = problem;
    for (let dir = dirname(path); dir !== "."; dir = dirname(dir)) {
      folders.add(dir);
    }
  }
  for (const folder of folders) {
    const problem = folderNameProblem(folder);
    if (problem) naming[`${folder}/`] = problem;
  }
  return { size, tokens, commands, naming, brands: measureBrands(files) };
}

export function checkStandards(files, baseline, ternaries = {}) {
  const { naming, ...metrics } = measure(files);
  metrics.ternaries = ternaries;
  const errors = caseCollisions(Object.keys(files));
  const notices = [];
  const next = {};
  for (const [key, unit, limit] of [
    ["size", "lines", MAX_LINES],
    ["tokens", "tokens", MAX_TOKENS],
    ["commands", "direct native calls in a view", 0],
    ["ternaries", "nested ternaries", 0],
    ["brands", "engine names in the shared flow", 0],
  ]) {
    const current = metrics[key];
    const previous = baseline[key] ?? {};
    next[key] = {};
    for (const [path, value] of Object.entries(current)) {
      const recorded = previous[path];
      if (recorded === undefined) {
        errors.push(`${path}: ${value} ${unit}, the limit is ${limit}`);
        continue;
      }
      if (value > recorded) {
        errors.push(`${path}: grew from ${recorded} to ${value} ${unit}`);
      }
      if (value < recorded) {
        notices.push(`${path}: shrank from ${recorded} to ${value} ${unit}, lower its number (--update)`);
      }
    }
    for (const path of Object.keys(previous).sort()) {
      if (!(path in current)) {
        errors.push(`${path}: gone or within the limit for ${unit}, unlist it (--update)`);
        continue;
      }
      next[key][path] = Math.min(current[path], previous[path]);
    }
  }
  for (const [path, problem] of Object.entries(naming)) {
    if (!baseline.naming.includes(path)) {
      errors.push(`${path}: name should be ${problem}`);
    }
  }
  for (const path of baseline.naming) {
    if (!(path in naming)) {
      errors.push(`${path}: gone or well named, unlist it (--update)`);
    }
  }

  next.naming = baseline.naming.filter((path) => path in naming).sort();
  return { errors, notices, next };
}

function readRepository() {
  const paths = execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  return Object.fromEntries(
    paths
      .split("\0")
      .filter((path) => !/^(graft|\.trail|\.omc)\//.test(path))
      .filter((path) => CODE.test(path) && existsSync(path))
      .map((path) => [path, readFileSync(path, "utf8")]),
  );
}

function main() {
  const files = readRepository();
  const baseline = JSON.parse(readFileSync(BASELINE, "utf8"));
  const ternaries = nestedTernaries();
  let result = checkStandards(files, baseline, ternaries);
  if (process.argv.includes("--update")) {
    writeFileSync(BASELINE, `${JSON.stringify(result.next, null, 2)}\n`);
    result = checkStandards(files, result.next, ternaries);
  }

  for (const notice of result.notices) console.log(`note: ${notice}`);
  for (const error of result.errors) console.error(`error: ${error}`);
  if (result.errors.length > 0) {
    console.error("See docs/contributing/code-standards.md");
    process.exit(1);
  }
  console.log("code standards: ok");
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.chdir(join(dirname(fileURLToPath(import.meta.url)), ".."));
  main();
}
