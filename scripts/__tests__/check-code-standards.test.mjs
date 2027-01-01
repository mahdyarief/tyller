import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { checkStandards, countLines } from "../check-code-standards.mjs";

const lines = (count) => "x\n".repeat(count);
const empty = { size: {}, tokens: {}, commands: {}, ternaries: {}, brands: {}, naming: [] };
const big = "web/src/core/big.ts";

describe("file size", () => {
  test("a new file may have 500 lines and no more", () => {
    assert.deepEqual(checkStandards({ [big]: lines(500) }, empty).errors, []);
    assert.deepEqual(checkStandards({ [big]: lines(501) }, empty).errors, [
      `${big}: 501 lines, the limit is 500`,
    ]);
  });

  test("a listed file may stay but not grow", () => {
    const baseline = { size: { [big]: 600 }, naming: [] };
    const same = checkStandards({ [big]: lines(600) }, baseline);
    assert.deepEqual([same.errors, same.notices], [[], []]);

    const grown = checkStandards({ [big]: lines(601) }, baseline);
    assert.deepEqual(grown.errors, [`${big}: grew from 600 to 601 lines`]);
    assert.equal(grown.next.size[big], 600);
  });

  test("a listed file that shrank asks for a lower number", () => {
    const shrunk = checkStandards(
      { [big]: lines(550) },
      { size: { [big]: 600 }, naming: [] },
    );
    assert.deepEqual(shrunk.errors, []);
    assert.match(shrunk.notices[0], /from 600 to 550 lines, lower its number/);
    assert.equal(shrunk.next.size[big], 550);
  });

  test("a listed file within the limit or gone must be unlisted", () => {
    const baseline = { size: { [big]: 600 }, naming: [] };
    for (const files of [{ [big]: lines(500) }, {}]) {
      const { errors, next } = checkStandards(files, baseline);
      assert.match(errors[0], /unlist it/);
      assert.deepEqual(next.size, {});
    }
  });

  test("tests, generated files and data tables are exempt", () => {
    for (const path of [
      "src-tauri/src/modules/git/tests/diff.rs",
      "src-tauri/src/modules/git/review_tests.rs",
      "src-tauri/src/modules/agent_tasks/tests.rs",
      "web/src/app/tests/remoteAppHarness.ts",
      "web/src/core/state.test.ts",
      "web/src/core/state.bench.ts",
      "web/src/core/bindings.ts",
      "web/src/core/editorBindings.ts",
      "src-tauri/crates/tyller-vt-sys/src/bindings.rs",
      "packages/ghostty-core/lib/official/abi.ts",
      "web/src/core/file-icons/fileIcons.ts",
    ]) {
      const { errors } = checkStandards({ [path]: lines(501) }, empty);
      assert.deepEqual(errors, [], path);
    }
  });

  test("inline Rust tests are not counted, code after them is", () => {
    const tests =
      '#[cfg(test)]\nmod tests {\n    fn a() {\n    }\n}\n#[cfg(all(test, unix))]\n#[allow(dead_code)]\nmod unix_tests {\n}\n';
    assert.equal(countLines("a.rs", `fn a() {}\n${tests}fn b() {}\n`), 2);
    assert.equal(countLines("a.rs", "mod tests {\n}\n"), 2);
    assert.equal(countLines("a.rs", "#[cfg(test)]\nmod tests;\nfn a() {}\n"), 3);
  });
});

describe("naming", () => {
  test("names follow the convention of their folder and language", () => {
    for (const path of [
      "src-tauri/src/modules/git/task_worktree.rs",
      "src-tauri/crates/tyller-state/src/lib.rs",
      "scripts/dist-graph.mjs",
      "web/src/core/gitChanges.ts",
      "web/src/core/useNarrowViewport.ts",
      "web/src/features/git-diff/DiffPane.tsx",
      "web/src/features/git-diff/tests/DiffPane.wrap.test.tsx",
      "web/src/ui/copy-button.tsx",
      "web/src/app/main.tsx",
    ]) {
      assert.deepEqual(checkStandards({ [path]: "" }, empty).errors, [], path);
    }
  });

  test("a badly named new file or folder fails", () => {
    for (const [path, wanted] of [
      ["src-tauri/src/modules/git/taskWorktree.rs", "snake_case"],
      ["scripts/distGraph.mjs", "kebab-case"],
      ["web/src/core/git-changes.ts", "camelCase"],
      ["web/src/features/tabs/tab-bar.tsx", "PascalCase"],
      ["web/src/ui/CopyButton.tsx", "kebab-case"],
      ["web/src/features/gitDiff/diff.ts", "kebab-case"],
    ]) {
      const { errors } = checkStandards({ [path]: "" }, empty);
      assert.equal(errors.length, 1, path);
      assert.match(errors[0], new RegExp(`name should be ${wanted}`));
    }
  });

  test("names that differ only in case fail", () => {
    const view = "web/src/features/tabs/TaskLinks.tsx";
    const check = (other) => checkStandards({ [view]: "", [other]: "" }, empty).errors;
    const model = "web/src/features/tabs/taskLinks.ts";
    assert.deepEqual(check(model), [`${model}: differs from ${view} only in upper and lower case`]);
    for (const other of [
      "web/src/features/tabs/taskLinkModel.ts",
      "web/src/features/tabs/taskLinks.test.ts",
      "web/src/features/tabs/tests/taskLinks.ts",
    ]) {
      assert.deepEqual(check(other), [], other);
    }
  });

  test("a PascalCase .ts file exports what it is named after", () => {
    const path = "web/src/core/GlyphAtlas.ts";
    const named = { [path]: "export class GlyphAtlas {}\n" };
    assert.deepEqual(checkStandards(named, empty).errors, []);
    const unnamed = { [path]: "export const atlas = 1;\n" };
    assert.equal(checkStandards(unnamed, empty).errors.length, 1);
  });

  test("a listed name passes until it is fixed", () => {
    const path = "web/src/core/git-changes.ts";
    const baseline = { size: {}, naming: [path] };
    assert.deepEqual(checkStandards({ [path]: "" }, baseline).errors, []);
    assert.match(checkStandards({}, baseline).errors[0], /unlist it/);
  });
});

test("the command sees untracked files, and --update never excuses them", () => {
  const root = mkdtempSync(join(tmpdir(), "code-standards-"));
  try {
    const list = join(root, "scripts/code-standards-baseline.json");
    const script = join(root, "scripts/check-code-standards.mjs");
    mkdirSync(join(root, "scripts"));
    cpSync(
      fileURLToPath(new URL("../check-code-standards.mjs", import.meta.url)),
      script,
    );
    execFileSync("git", ["init", "-q"], { cwd: root });
    const project = fileURLToPath(new URL("../../", import.meta.url));
    symlinkSync(join(project, "node_modules"), join(root, "node_modules"), "junction");
    cpSync(join(project, "biome.json"), join(root, "biome.json"));
    mkdirSync(join(root, "web/src"), { recursive: true });
    writeFileSync(list, JSON.stringify(empty));
    const run = (...args) =>
      spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });

    const view = "web/src/View.tsx";
    const source = (n) =>
      'import {commands as api} from "@/core/commands";\n' +
      "api\n.run(a ? b : c ? d : e);\n".repeat(n);
    const large = "scripts/large.mjs";
    const write = (n) => {
      writeFileSync(join(root, view), source(n));
      writeFileSync(join(root, large), "é".repeat(10000 + n * 2));
    };
    const expected = (n) => ({
      ...empty,
      commands: { [view]: n },
      ternaries: { [view]: n },
      tokens: { [large]: 5000 + n },
    });
    write(0);
    const clean = run();
    assert.equal(clean.status, 0, clean.stderr);
    write(3);
    const added = run("--update");
    assert.equal(added.status, 1);
    for (const rule of ["tokens", "nested ternaries", "direct native calls"]) {
      assert.ok(added.stderr.includes(rule), added.stderr);
    }
    assert.deepEqual(JSON.parse(readFileSync(list, "utf8")), empty);
    writeFileSync(list, JSON.stringify(expected(2)));
    const grown = run("--update");
    assert.equal(grown.status, 1);
    assert.equal(grown.stderr.match(/grew from/g)?.length, 3);
    assert.deepEqual(JSON.parse(readFileSync(list, "utf8")), expected(2));
    write(1);
    assert.equal(run().status, 0);
    assert.equal(run("--update").status, 0);
    assert.deepEqual(JSON.parse(readFileSync(list, "utf8")), expected(1));
    write(0);
    assert.equal(run("--update").status, 0);
    writeFileSync(join(root, "scripts/big.mjs"), lines(501));
    assert.equal(run().status, 1);
    assert.equal(run("--update").status, 1);
    assert.deepEqual(JSON.parse(readFileSync(list, "utf8")), empty);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("size exemptions cover tokens and measure UTF-8 bytes", () => {
  const long = "é".repeat(10001);
  const files = {
    "web/src/core/state.test.ts": long,
    "web/src/core/file-icons/fileIcons.ts": long,
    "web/src/core/bindings.ts": long,
    "a.rs": `#[cfg(test)]\nmod tests {\n    // ${long}\n}\n`,
  };
  assert.deepEqual(checkStandards(files, empty).errors, []);
  assert.match(checkStandards({ [big]: long }, empty).errors[0], /5001 tokens/);
});

test("view calls exclude strings, comments and feature functions", () => {
  const code = `import { commands } from "@/core/bindings";
    // commands.run()
    const label = "commands.run()";
    const view = <button onClick={() => load()} />;`;
  const view = "web/src/View.tsx";
  assert.deepEqual(checkStandards({ [view]: code }, empty).errors, []);
  const call = code + 'commands["run"]()';
  assert.equal(checkStandards({ [view]: call }, empty).errors.length, 1);
  assert.deepEqual(checkStandards({ [big]: call }, empty).errors, []);
});

test("PR subjects accept documented types and release bumps", async () => {
  const { validSubject } = await import("../check-commits.mjs");
  for (const subject of [
    "feat: add a view", "fix(ui)!: rename a prop", "security(fs): validate paths",
    "chore(deps): bump a package", "build: publish assets", "ci: check subjects",
    "perf: trim startup", "refactor: split views", "docs: update rules",
    "test: cover release bumps", "Bump version to 1.2.0",
  ]) assert.ok(validSubject(subject), subject);
  for (const subject of [
    "wip", "style: unsupported", "feat(): empty scope", "fix:  ",
    "docs:no space", "Bump version to something", "Merge branch 'main'",
  ]) assert.equal(validSubject(subject), false, subject);
});

test("the shared Coordinator flow does not name an engine", () => {
  const bot = "src-tauri/src/modules/workspace_state/coordinator_bot";
  const flow = `${bot}/runner/app_host.rs`;
  const code = "fn f(e: ChatEngine) -> bool {\n    e == ChatEngine::Nova || e.id() == \"nova\"\n}\n";
  const files = {
    [`${bot}/registry/mod.rs`]: 'pub const Nova: Self = Self::new("nova");\n',
    [`${bot}/acp/nova.rs`]: code,
    [`${bot}/runner/tests.rs`]: code,
    "src-tauri/src/modules/other.rs": code,
  };
  assert.deepEqual(checkStandards(files, empty).errors, []);
  assert.deepEqual(checkStandards({ ...files, [flow]: code }, empty).errors, [
    `${flow}: 2 engine names in the shared flow, the limit is 0`,
  ]);
  const listed = { ...empty, brands: { [flow]: 1 } };
  assert.match(checkStandards({ ...files, [flow]: code }, listed).errors[0], /grew from 1 to 2/);
});

test("workers and the Usage panel name an agent only in their lists", () => {
  const modules = "src-tauri/src/modules";
  const files = {
    [`${modules}/agent_adapters/workers.rs`]:
      '    Worker {\n        id: "nova",\n        program: "nova-cli",\n    },\n',
    [`${modules}/agent_usage/agents.rs`]: '    Agent {\n        provider: "vega",\n    },\n',
  };
  assert.deepEqual(checkStandards(files, empty).errors, []);
  for (const [path, name] of [
    [`${modules}/agent_adapters/reach.rs`, "nova-cli"],
    [`${modules}/agent_usage/scan.rs`, "nova"],
    [`${modules}/workspace_state/worker_tabs.rs`, "vega"],
  ]) {
    assert.deepEqual(checkStandards({ ...files, [path]: `const A: &str = "${name}";\n` }, empty).errors, [
      `${path}: 1 engine names in the shared flow, the limit is 0`,
    ]);
  }
});
