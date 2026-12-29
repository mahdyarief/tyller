// @vitest-environment node
import { expect, it } from "vitest";
import { sharedJisonPlugin } from "../../../sharedJisonPlugin.ts";

const id = "/deps/mermaid/dist/chunks/mermaid.core/pieDiagram-A.mjs";
const diagram = (rule: string, limit = 20) => `var parser2 = {
  table: ["${rule}"],
  parse: /* @__PURE__ */ __name(function parse(input) {
    return this.lexer.lex(input) + this.table[0];
  }, "parse")
};
var lexer = {
  EOF: 1,
  parseError: /* @__PURE__ */ __name(function parseError(str) {
    throw new Error(str);
  }, "parseError"),
  lex: /* @__PURE__ */ __name(function lex(input) {
    return input.slice(0, ${limit}) + this.rules[0];
  }, "lex"),
  stateStackSize: /* @__PURE__ */ __name(function stateStackSize() {
    return 0;
  }, "stateStackSize"),
  options: {},
  rules: ["${rule}"]
};
`;

const imported = (code = "") => /from "(.+)";/.exec(code)?.[1];

it("shares one runtime and keeps each diagram's own rules", async () => {
  const plugin = sharedJisonPlugin();
  const results = ["a", "b"].map((rule) => plugin.transform(diagram(rule), id));
  const [first, second] = results.map((result) => imported(result?.code));
  expect(first).toBeTruthy();
  expect(second).toBe(first);
  const runtime = JSON.parse(`"${first}"`) as string;
  expect(plugin.resolveId(runtime)).toBe(runtime);

  const source = plugin.load(runtime);
  const { parse, lexer } = (await import(
    `data:text/javascript,${encodeURIComponent(String(source))}`
  )) as { parse: unknown; lexer: object };
  const run = new Function(
    "jison$parse",
    "jison$lexer",
    `${results[1]?.code.replace(/^import.*$/m, "")}
    parser2.lexer = lexer;
    return parser2.parse("text");`,
  ) as (...runtime: unknown[]) => string;
  expect(run(parse, lexer)).toBe("textbb");
});

it("keeps a different runtime apart and leaves other files alone", () => {
  const plugin = sharedJisonPlugin();
  const own = imported(plugin.transform(diagram("a"), id)?.code);
  expect(imported(plugin.transform(diagram("a", 9), id)?.code)).not.toBe(own);
  expect(
    plugin.transform(diagram("a"), "/src/pieDiagram-A.mjs"),
  ).toBeUndefined();
  expect(plugin.transform("var lexer = {};", id)).toBeUndefined();
  expect(plugin.transform(diagram("a") + diagram("b"), id)).toBeUndefined();
});
