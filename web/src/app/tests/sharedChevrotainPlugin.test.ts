// @vitest-environment node
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, expect, it } from "vitest";
import { sharedChevrotainPlugin } from "../../../sharedChevrotainPlugin.ts";

const bundled = `// node_modules/chevrotain@13.2.0/lib/lexer.js
var Lexer = class {};
var Parser = class {};
var EOF = createToken();
function createToken() {}
function tokenMatcher() {}
`;
const importer = "/deps/mermaid/usecaseDiagram-A.mjs";
let root: string;
let chunk: string;

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "tyller-chevrotain-"));
  const dist = join(root, "@mermaid-js/parser/dist");
  mkdirSync(join(dist, "chunks/mermaid-parser.core"), { recursive: true });
  chunk = join(dist, "chunks/mermaid-parser.core/chunk-A.mjs");
  writeFileSync(chunk, bundled);
});
afterEach(() => rmSync(root, { recursive: true }));

function resolve(version: string, from = importer) {
  const own = { id: `/deps/chevrotain@${version}/lib/api.js` };
  const parser = { id: join(root, "@mermaid-js/parser/dist/parser.mjs") };
  const context = {
    resolve: async (id: string) => (id === "chevrotain" ? own : parser),
  };
  const { resolveId } = sharedChevrotainPlugin();
  return resolveId.call(context as never, "chevrotain", from);
}

it("shares the bundled Chevrotain only when the versions match", async () => {
  const id = await resolve("13.2.0");
  expect(id).toBe(`\0tyller-shared-chevrotain?${chunk}`);
  expect(sharedChevrotainPlugin().load(String(id))).toContain(
    `chevrotain$Lexer as Lexer`,
  );
  expect(await resolve("14.0.0")).toEqual({
    id: "/deps/chevrotain@14.0.0/lib/api.js",
  });
  expect(await resolve("13.2.0", "/deps/other.mjs")).toBeUndefined();
});

it("exports the bundled names only when all of them exist", () => {
  const { transform } = sharedChevrotainPlugin();
  expect(transform(bundled, chunk)?.code).toContain(
    "Parser as chevrotain$Parser",
  );
  const incomplete = bundled.replace("var Parser", "var Parser2");
  expect(transform(incomplete, chunk)).toBeUndefined();
  expect(transform(bundled, "/src/chunk-A.mjs")).toBeUndefined();
});
