// Guards the rules in docs/contributing/code-standards.md: source files stay
// within 500 lines and new files and folders follow the naming convention.
// What already broke a rule is listed in code-standards-baseline.json, and
// that list may only shrink.
//
// CLI:  node scripts/check-code-standards.mjs            (exits 1 on a violation)
//       node scripts/check-code-standards.mjs --update   (lowers and removes
//       baseline entries; never adds or raises one)
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const MAX_LINES = 500;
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

export function countLines(path, text) {
  const source = path.endsWith(".rs")
    ? text.replaceAll("\r\n", "\n").replace(RUST_INLINE_TESTS, "")
    : text;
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

function measure(files) {
  const size = {};
  const naming = {};
  const folders = new Set();
  for (const [path, text] of Object.entries(files)) {
    if (!CODE.test(path) || isGenerated(path)) continue;

    if (!TEST.test(path) && !DATA_TABLES.includes(path)) {
      const lines = countLines(path, text);
      if (lines > MAX_LINES) size[path] = lines;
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
  return { size, naming };
}

/**
 * @param files path to text, for every file of the repository
 * @param baseline the committed list, or null to record today's state
 */
export function checkStandards(files, baseline) {
  const { size, naming } = measure(files);
  const known = baseline ?? { size, naming: Object.keys(naming) };
  const errors = [];
  const notices = [];

  for (const [path, lines] of Object.entries(size)) {
    const recorded = known.size[path];
    if (recorded === undefined) {
      errors.push(`${path}: ${lines} lines, the limit is ${MAX_LINES}`);
    } else if (lines > recorded) {
      errors.push(`${path}: grew from ${recorded} to ${lines} lines`);
    } else if (lines < recorded) {
      notices.push(
        `${path}: shrank from ${recorded} to ${lines} lines, lower its number (--update)`,
      );
    }
  }
  for (const [path, problem] of Object.entries(naming)) {
    if (!known.naming.includes(path)) {
      errors.push(`${path}: name should be ${problem}`);
    }
  }
  for (const path of Object.keys(known.size)) {
    if (!(path in size)) {
      errors.push(`${path}: gone or within the limit, unlist it (--update)`);
    }
  }
  for (const path of known.naming) {
    if (!(path in naming)) {
      errors.push(`${path}: gone or well named, unlist it (--update)`);
    }
  }

  const next = {
    size: Object.fromEntries(
      Object.keys(known.size)
        .filter((path) => path in size)
        .sort()
        .map((path) => [path, Math.min(size[path], known.size[path])]),
    ),
    naming: known.naming.filter((path) => path in naming).sort(),
  };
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
      .filter((path) => CODE.test(path) && existsSync(path))
      .map((path) => [path, readFileSync(path, "utf8")]),
  );
}

function main() {
  const files = readRepository();
  const baseline = existsSync(BASELINE)
    ? JSON.parse(readFileSync(BASELINE, "utf8"))
    : null;
  let result = checkStandards(files, baseline);
  if (process.argv.includes("--update")) {
    writeFileSync(BASELINE, `${JSON.stringify(result.next, null, 2)}\n`);
    result = checkStandards(files, result.next);
  } else if (!baseline) {
    throw new Error(`${BASELINE} is missing`);
  }

  for (const notice of result.notices) console.log(`note: ${notice}`);
  for (const error of result.errors) console.error(`error: ${error}`);
  if (result.errors.length > 0) {
    console.error("See docs/contributing/code-standards.md");
    process.exit(1);
  }
  console.log(
    `code standards: ok (${Object.keys(result.next.size).length} files over ${MAX_LINES} lines and ${result.next.naming.length} names still listed)`,
  );
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.chdir(join(dirname(fileURLToPath(import.meta.url)), ".."));
  main();
}
