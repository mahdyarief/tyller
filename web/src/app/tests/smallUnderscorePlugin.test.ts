// @vitest-environment node
import { globSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { expect, it } from "vitest";
import { UNDERSCORE_FUNCTIONS } from "../../../smallUnderscorePlugin";

it("ships every underscore function its users call", () => {
  const mammoth = createRequire(
    createRequire(import.meta.url).resolve("mammoth"),
  );
  const lop = createRequire(mammoth.resolve("lop"));
  const roots = [
    resolve(dirname(mammoth.resolve("./index.js")), ".."),
    dirname(mammoth.resolve("lop")),
    dirname(lop.resolve("duck")),
  ];
  const used = new Set<string>();
  for (const root of roots)
    for (const file of globSync("**/*.js", {
      cwd: root,
      exclude: (name) => /^(node_modules|test|mammoth\.browser.*)$/.test(name),
    }))
      for (const [, name] of readFileSync(resolve(root, file), "utf8").matchAll(
        /\b_\.(\w+)/g,
      ))
        used.add(name);
  expect(used.size).toBeGreaterThan(15);
  expect([...used].filter((name) => !UNDERSCORE_FUNCTIONS.includes(name)))
    .toEqual([]);
});
